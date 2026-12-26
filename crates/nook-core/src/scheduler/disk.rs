//! Measuring what the worktrees take on the disk, see [`crate::disk_use`].
//!
//! A worktree is measured after a run, which includes its gates, and never during one: the number
//! would be old at once, and the agent and the gates need the disk. That is also when Nook has
//! changed most. A person can change the worktree as well, so it is measured again once a day.
//! Nothing is measured because a client asks.
//!
//! One worktree is measured at a time, on a thread of its own, without a lock of the project. A
//! directory on a disk that is away can keep a thread for ever. Such a thread is left alone, and the
//! others go on. For the same reason, a request never looks at a worktree: it gets what was found
//! last, and what the events of the tasks say.
//!
//! The numbers are only in memory. They can be found out again at any time, and nobody knows what
//! has changed while no daemon ran.

mod stuck;
#[cfg(test)]
mod tests;

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, SystemTime};

use tokio::task::spawn_blocking;
use tokio::time::sleep;

use self::stuck::Stuck;
use super::Scheduler;
use super::reclaim::settings_and_kept;
use crate::Error;
use crate::config::load_project;
use crate::disk_use::{DiskUse, ProjectDiskUse};
use crate::error::describe;
use crate::prepared::normalized;
use crate::project::{ProjectName, Registry};
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::task_git::TaskGit;
use crate::worktree;
use crate::worktree::measure::{BURST, Pace, Shared, measure};
use crate::worktree::reclaim::can_go;

/// How long a number stays at least, however often the task runs meanwhile.
const SHORTEST: Duration = Duration::from_mins(10);

/// How long a number stays that is not complete, if the task does not run again.
const PARTLY: Duration = Duration::from_hours(1);

/// The same for one that is.
const LONGEST: Duration = Duration::from_hours(24);

/// How long a measure may give no sign before the others go on without it.
const PATIENCE: Duration = Duration::from_mins(5);

type Key = (ProjectName, TaskId);

/// Tells a worktree from another one that somebody puts at the same path.
type Identity = (u64, Option<SystemTime>);

/// Which of the worktrees that a task has one after the other something is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Which {
    /// How many Nook has made for the task.
    made: u32,
    /// Whether it is what is left of it, because Nook has removed it or tried to.
    is_closed: bool,
}

impl Which {
    /// The last one of `task`, or `None` if Nook has made none: what is at its path is somebody
    /// else's then.
    pub(super) fn of(task: &Task, history: &History) -> Option<Self> {
        let is_closed = task.state.is_closed();
        // Of a closed one, it is recorded that the worktree is removed.
        let is_its_own = if is_closed {
            history.base_commit.is_some()
        } else {
            history.has_recorded_worktree()
        };
        let made = history.worktrees;
        is_its_own.then_some(Self { made, is_closed })
    }
}

/// What was found out about the worktrees.
#[derive(Debug, Default)]
pub(super) struct Measures {
    /// Whether it was there the last time that somebody could tell.
    there: HashMap<Key, (Which, bool)>,
    /// The last number of each.
    last: HashMap<Key, Measure>,
    /// How often output was removed from any worktree.
    reclaimed: u64,
}

impl Measures {
    /// Whether the worktree is there. One of a closed task is only if it was seen.
    fn is_there(&self, key: &Key, which: Which) -> bool {
        let seen = self.there.get(key).filter(|(seen, _)| *seen == which);
        seen.map_or(!which.is_closed, |(_, is_there)| *is_there)
    }

    /// The last number, if it is about this worktree and that is there.
    fn last(&self, key: &Key, which: Which) -> Option<&Measure> {
        let last = self.last.get(key)?;
        (last.which == which && self.is_there(key, which)).then_some(last)
    }

    /// Notes what is at the path of the worktree now, or that nothing is.
    fn note(&mut self, key: &Key, which: Which, identity: Option<Identity>) {
        self.there.insert(key.clone(), (which, identity.is_some()));
        self.last
            .retain(|of, last| of != key || Some(last.identity) == identity);
    }
}

#[derive(Debug, Clone)]
struct Measure {
    which: Which,
    identity: Identity,
    /// How many runs the task had, or `None` if Nook has removed output since.
    runs: Option<u32>,
    disk: DiskUse,
    shared: Arc<Shared>,
}

impl Measure {
    /// Whether the worktree of a task that had `runs` is to be measured again.
    fn is_old(&self, runs: u32, now: SystemTime) -> bool {
        let is_sure = self.disk.is_complete && self.disk.reclaimable_bytes.is_some();
        let limit = if self.runs != Some(runs) {
            SHORTEST
        } else if is_sure {
            LONGEST
        } else {
            PARTLY
        };
        // The clock can have been set back.
        let age = now.duration_since(self.disk.measured_at);
        !age.is_ok_and(|age| age < limit)
    }
}

/// A worktree that is there.
struct Place {
    task: Task,
    which: Which,
    identity: Identity,
}

/// The tasks in `store` that have a worktree if it was not removed. If several had one at the same
/// path, the open one is the first, and then the latest.
fn with_worktree(store: &EventStore) -> Result<Vec<(Task, Which)>, Error> {
    let mut tasks = store.tasks()?;
    tasks.sort_by_key(|task| (task.state.is_closed(), Reverse(task.id)));
    let mut found = Vec::new();
    for task in tasks {
        let which = Which::of(&task, &store.history(task.id)?);
        found.extend(which.map(|which| (task, which)));
    }
    Ok(found)
}

/// What is at the path of a worktree, or `None` if nothing is.
fn identity_of(worktree: &Path) -> Result<Option<Identity>, String> {
    if worktree::is_gone(worktree)? {
        return Ok(None);
    }
    let found = fs::symlink_metadata(worktree).map_err(|error| error.to_string())?;
    Ok(Some((found.ino(), found.created().ok())))
}

impl Scheduler {
    /// Measures the worktrees whose number is missing or old, now, each time a run has ended, and
    /// each time `interval` has passed. Never returns.
    pub(crate) async fn measure_worktrees(self, interval: Duration) {
        let mut ended = self.0.ended.subscribe();
        // By the project, and by the task if it is about its worktree alone.
        let mut stuck: Stuck<(ProjectName, Option<TaskId>)> = Stuck::new(PATIENCE);
        loop {
            ended.mark_unchanged();
            let this = self.clone();
            // A panic is already reported by the panic hook.
            let projects = spawn_blocking(move || this.projects_with_tasks()).await;
            for project in projects.unwrap_or_default() {
                let (this, name) = (self.clone(), project.clone());
                let look = move |go_on: &mut dyn FnMut() -> bool| {
                    this.to_measure(&name, SystemTime::now(), go_on)
                };
                let due = stuck.run((project.clone(), None), look).await;
                for place in due.unwrap_or_default() {
                    let (this, name) = (self.clone(), project.clone());
                    let key = (project.clone(), Some(place.task.id));
                    let work = move |go_on: &mut dyn FnMut() -> bool| {
                        this.measure_now(&name, &place, go_on);
                    };
                    stuck.run(key, work).await;
                }
            }
            tokio::select! {
                () = sleep(interval) => {}
                _ = ended.changed() => {}
            }
        }
    }

    fn projects_with_tasks(&self) -> Vec<ProjectName> {
        let registry = Registry::load(&self.0.nook).unwrap_or_else(|error| {
            tracing::error!(error = describe(&error), "could not read the projects");
            Registry::default()
        });
        let names = registry.projects().map(|project| project.name);
        // Opening the database would make one.
        let has_tasks = |name: &ProjectName| self.0.nook.database(name).exists();
        names.filter(has_tasks).collect()
    }

    /// Looks which worktrees of `project` are there, unless `go_on` ends that. Returns those that
    /// are to be measured at `now`.
    fn to_measure(
        &self,
        project: &ProjectName,
        now: SystemTime,
        go_on: &mut dyn FnMut() -> bool,
    ) -> Vec<Place> {
        let found = self
            .open_store(project)
            .and_then(|store| with_worktree(&store));
        let found = found.unwrap_or_else(|error| {
            let error = describe(&error);
            tracing::warn!(%project, error, "could not look for worktrees to measure");
            Vec::new()
        });
        let mut due = Vec::new();
        let mut paths = HashSet::new();
        for (task, which) in found {
            if !go_on() {
                break;
            }
            let key = (project.clone(), task.id);
            let is_another = !paths.insert(task.worktree.clone());
            let identity = if is_another {
                None
            } else {
                match identity_of(&task.worktree) {
                    Ok(identity) => identity,
                    Err(error) => {
                        // What was known stays, because the disk can be away.
                        tracing::debug!(%project, task = %task.id, error, "cannot see the worktree");
                        continue;
                    }
                }
            };
            let is_old = self.with_measures(|measures| {
                measures.note(&key, which, identity);
                let last = measures.last(&key, which);
                last.is_none_or(|last| last.is_old(task.runs, now))
            });
            if let Some(identity) = identity
                && is_old
                && task.state.is_finished()
            {
                due.push(Place {
                    task,
                    which,
                    identity,
                });
            }
        }
        due
    }

    /// Measures the worktree `at` a place, unless `go_on` or a run of the task ends that.
    fn measure_now(&self, project: &ProjectName, at: &Place, go_on: &mut dyn FnMut() -> bool) {
        let task = &at.task;
        let measured_at = SystemTime::now();
        let reclaimed = self.with_measures(|measures| measures.reclaimed);
        // It fails once the daemon stops.
        let mut may_go_on = || go_on() && self.is_over(project, task.id).unwrap_or(false);
        let mut pace = Pace::new(BURST, &mut may_go_on);
        let outputs = self.outputs(project, task, &mut pace).inspect_err(|error| {
            let error = describe(error);
            tracing::warn!(%project, task = %task.id, error, "could not look for output");
        });
        let dirs = outputs.as_deref().unwrap_or_default();
        let Some(measured) = measure(&task.worktree, dirs, &mut pace) else {
            tracing::debug!(%project, task = %task.id, "did not measure the worktree");
            return;
        };
        let is_known = outputs.is_ok() && measured.output.is_complete;
        let disk = DiskUse {
            bytes: measured.all.bytes,
            is_complete: measured.all.is_complete,
            reclaimable_bytes: is_known.then_some(measured.output.bytes),
            measured_at,
        };
        self.with_measures(|measures| {
            let is_as_it_was = measures.reclaimed == reclaimed;
            let measure = Measure {
                which: at.which,
                identity: at.identity,
                runs: is_as_it_was.then_some(task.runs),
                disk,
                shared: Arc::new(measured.shared),
            };
            measures.last.insert((project.clone(), task.id), measure);
        });
    }

    /// The directories in the worktree of `task` that Nook can remove before the worktree goes, now
    /// or once nobody uses the task.
    fn outputs(
        &self,
        project: &ProjectName,
        task: &Task,
        pace: &mut Pace<'_>,
    ) -> Result<Vec<PathBuf>, Error> {
        if task.state.is_closed() {
            return Ok(Vec::new());
        }
        let nook = &self.0.nook;
        let (registered, loaded) = load_project(nook, project)?;
        let history = self.open_store(project)?.history(task.id)?;
        let (_, kept) = settings_and_kept(&history, &loaded.config);
        let index = nook.disk_index(project, task.id);
        let repo = &registered.git_dir;
        let git = TaskGit::reopen_as_it_is(task.id, repo, &task.worktree, index)?;
        let mut outputs = Vec::new();
        for dir in &loaded.config.reclaim {
            if can_go(&git, dir, &kept, pace)? {
                outputs.push(normalized(dir));
            }
        }
        Ok(outputs)
    }

    /// Notes that output was removed from the worktree of task `id`, so that its number is old.
    pub(super) fn note_reclaimed(&self, project: &ProjectName, id: TaskId) {
        self.with_measures(|measures| {
            measures.reclaimed += 1;
            if let Some(measure) = measures.last.get_mut(&(project.clone(), id)) {
                measure.runs = None;
            }
        });
    }

    /// What this worktree of task `id` took on the disk when it was measured last.
    pub(super) fn disk_use(
        &self,
        project: &ProjectName,
        id: TaskId,
        which: Which,
    ) -> Option<DiskUse> {
        let key = (project.clone(), id);
        self.with_measures(|measures| Some(measures.last(&key, which)?.disk.clone()))
    }

    /// What the worktrees of `project` take together, or `None` if they could not be found.
    pub(crate) async fn project_disk_use(&self, project: &ProjectName) -> Option<ProjectDiskUse> {
        let name = project.clone();
        self.blocking(move |this| {
            let found = this
                .open_store(&name)
                .and_then(|store| with_worktree(&store));
            let found = found.inspect_err(|error| {
                let error = describe(error);
                tracing::warn!(project = %name, error, "could not find the worktrees");
            });
            Some(this.sum_of(&name, found.ok()?))
        })
        .await
    }

    /// The sum of what is known about the worktrees `found`. A file that several of them have
    /// counts once.
    fn sum_of(&self, project: &ProjectName, found: Vec<(Task, Which)>) -> ProjectDiskUse {
        let mut sum = ProjectDiskUse::default();
        let mut all_shared = Vec::new();
        let mut paths = HashSet::new();
        for (task, which) in found {
            let key = (project.clone(), task.id);
            let known = self.with_measures(|measures| {
                let last = measures.last(&key, which).cloned();
                measures.is_there(&key, which).then_some(last)
            });
            let Some(last) = known.filter(|_| paths.insert(task.worktree)) else {
                continue;
            };
            sum.add(last.as_ref().map(|last| &last.disk));
            all_shared.extend(last.map(|last| last.shared));
        }
        let mut files = HashSet::new();
        for shared in &all_shared {
            for &(file, bytes) in &shared.files {
                if !files.insert((shared.device, file)) {
                    sum.bytes = sum.bytes.saturating_sub(bytes);
                }
            }
        }
        sum
    }

    fn with_measures<T>(&self, work: impl FnOnce(&mut Measures) -> T) -> T {
        let measures = self.0.measures.lock();
        work(&mut measures.unwrap_or_else(PoisonError::into_inner))
    }
}
