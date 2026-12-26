//! Measuring what the worktrees take on the disk, see [`crate::disk_use`].
//!
//! A worktree is measured after a run, which includes its gates, and never during one: the number
//! would be old at once, and the agent and the gates need the disk. That is also when Nook has
//! changed most. A person can change the worktree as well, so it is measured again once a day.
//! While Nook itself removes output, there is no number, and a new one is measured right after that.
//! Nothing is measured because a client asks.
//!
//! Right after a run, files can still lack their blocks, see [`crate::worktree::measure`]. Then the
//! worktree is measured a second time as soon as they have to be there.
//!
//! One worktree is measured at a time, on a thread of its own, without a lock of the project. A
//! disk that is away can keep a thread for ever. Such a thread is left alone. The other worktrees on
//! that disk wait until it answers, and the projects on others go on. For the same reason, a request
//! never looks at a worktree: it gets what was found last, and what the events of the tasks say.
//!
//! The numbers are only in memory. They can be found out again at any time, and nobody knows what
//! has changed while no daemon ran.

mod stuck;
#[cfg(test)]
mod tests;

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::future::pending;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::{Arc, PoisonError};
use std::thread::Builder;
use std::time::{Duration, SystemTime};

use tokio::sync::mpsc;
use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep_until};

use self::stuck::Stuck;
use super::Scheduler;
use super::reclaim::settings_and_kept;
use crate::Error;
use crate::config::load_project;
use crate::disk_use::{DiskUse, ProjectDiskUse};
use crate::error::describe;
use crate::prepared::normalized;
use crate::project::{Project, ProjectName, Registry};
use crate::store::EventStore;
use crate::task::{Task, TaskId};
use crate::task_git::TaskGit;
use crate::worktree;
use crate::worktree::measure::{BURST, Pace, SETTLED, Shared, measure};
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
    pub(super) fn of(task: &Task) -> Option<Self> {
        let is_closed = task.state.is_closed();
        let made = if is_closed {
            // It is recorded that this one is removed.
            task.worktrees.last()
        } else {
            task.worktrees.current()
        };
        made.map(|made| Self { made, is_closed })
    }
}

/// The disks that the worktrees and the repository of a project are on, as far as they are known.
type Disks = [Option<u64>; 2];

fn disks_of(paths: &[PathBuf; 2]) -> Disks {
    paths.each_ref().map(|path| {
        // The worktrees may not be there yet, or not now.
        let mut nearest = path.ancestors().filter_map(|path| fs::metadata(path).ok());
        nearest.next().map(|found| found.dev())
    })
}

/// What was found out about the worktrees.
#[derive(Debug, Default)]
pub(super) struct Measures {
    /// Whether it was there the last time that somebody could tell.
    there: HashMap<Key, (Which, bool)>,
    /// The last number of each.
    last: HashMap<Key, Measure>,
    /// How often Nook began to remove output from a worktree, and how often it ended that.
    removals: HashMap<Key, (u64, u64)>,
}

/// Nook removes output from a worktree until this is dropped.
pub(super) struct Removal<'a> {
    scheduler: &'a Scheduler,
    key: Key,
    /// Whether any output is gone. If none is, the last number is still right.
    pub(super) is_gone: bool,
}

impl Drop for Removal<'_> {
    fn drop(&mut self) {
        self.scheduler.with_measures(|measures| {
            measures.removals.entry(self.key.clone()).or_default().1 += 1;
            if self.is_gone {
                measures.last.remove(&self.key);
            }
        });
        // Output that can never be moved would be measured again and again.
        if self.is_gone {
            self.scheduler.0.reclaimed.notify_one();
        }
    }
}

impl Measures {
    /// Whether the worktree is there. One of a closed task is only if it was seen.
    fn is_there(&self, key: &Key, which: Which) -> bool {
        let seen = self.there.get(key).filter(|(seen, _)| *seen == which);
        seen.map_or(!which.is_closed, |(_, is_there)| *is_there)
    }

    /// The last number, if it is about this worktree and that is there. There is none while Nook
    /// removes output, so that nobody offers what goes.
    fn last(&self, key: &Key, which: Which) -> Option<&Measure> {
        self.removed(key)?;
        let last = self.last.get(key)?;
        (last.which == which && self.is_there(key, which)).then_some(last)
    }

    /// Notes what is at the path of the worktree now, or that nothing is.
    fn note(&mut self, key: &Key, which: Which, identity: Option<Identity>) {
        self.there.insert(key.clone(), (which, identity.is_some()));
        let last = self.last.get(key).map(|last| last.identity);
        if last != identity {
            self.last.remove(key);
        }
    }

    /// How often output was removed from the worktree, or `None` while that is going on.
    fn removed(&self, key: &Key) -> Option<u64> {
        let (begun, ended) = self.removals.get(key).copied().unwrap_or_default();
        (begun == ended).then_some(ended)
    }
}

#[derive(Debug, Clone)]
struct Measure {
    which: Which,
    identity: Identity,
    /// How many runs the task had.
    runs: u32,
    disk: DiskUse,
    /// Whether another one follows once the files have settled. That one has no other, or a program
    /// that writes a file with a hole all the time would make Nook measure all the time.
    is_early: bool,
    shared: Arc<Shared>,
}

impl Measure {
    /// Whether the worktree of a task that had `runs` is to be measured again.
    fn is_old(&self, runs: u32, now: SystemTime) -> bool {
        let is_sure = self.disk.is_complete && self.disk.reclaimable_bytes.is_some();
        let limit = if self.runs != runs {
            SHORTEST
        } else if self.is_early {
            SETTLED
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
    let found = tasks.into_iter().filter_map(|task| {
        let which = Which::of(&task)?;
        Some((task, which))
    });
    Ok(found.collect())
}

/// What is at the path of a worktree, or `None` if nothing is.
fn identity_of(worktree: &Path) -> Result<Option<Identity>, String> {
    // A link is not followed: what it leads to can be on a disk that is away.
    let found = match fs::symlink_metadata(worktree) {
        Err(_) if worktree::is_gone(worktree)? => return Ok(None),
        found => found.map_err(|error| error.to_string())?,
    };
    Ok(Some((found.ino(), found.created().ok())))
}

impl Scheduler {
    /// Measures the worktrees whose number is missing or old, now, each time a run has ended or Nook
    /// has removed output, and each time `interval` has passed. Never returns.
    pub(crate) async fn measure_worktrees(self, interval: Duration) {
        self.measure_on(interval, SETTLED, disks_of).await;
    }

    /// Does that with what `disks_of` says about the directory of the worktrees and the repository
    /// of a project. Nobody waits for that answer, because it never comes if a disk is away. If a
    /// measure was [early](Measure::is_early), this also looks again after `settled`.
    async fn measure_on(
        self,
        interval: Duration,
        settled: Duration,
        disks_of: impl Fn(&[PathBuf; 2]) -> Disks + Clone + Send + 'static,
    ) {
        let mut ended = self.0.ended.subscribe();
        let mut stuck = Stuck::new(PATIENCE);
        let (answer, mut answers) = mpsc::unbounded_channel();
        // The projects without an answer yet, each with its repository: another one can get the
        // same name meanwhile.
        let mut asked = HashSet::new();
        // When every early number is old. It stays if something else comes first.
        let mut again: Option<Instant> = None;
        loop {
            ended.mark_unchanged();
            let this = self.clone();
            // A panic is already reported by the panic hook.
            let projects = spawn_blocking(move || this.registered()).await;
            for project in projects.unwrap_or_default() {
                let paths = [
                    self.0.nook.worktrees(&project.name),
                    project.git_dir.clone(),
                ];
                let project = (project.name, project.git_dir);
                if !asked.insert(project.clone()) {
                    continue;
                }
                let (answer, disks_of) = (answer.clone(), disks_of.clone());
                let whom = project.clone();
                let ask = move || {
                    let _ = answer.send((whom, disks_of(&paths)));
                };
                if let Err(error) = Builder::new().name("disks".to_owned()).spawn(ask) {
                    tracing::warn!(%error, "could not start a thread to look at the disks");
                    asked.remove(&project);
                }
            }
            let mut next = pin!(sleep_until(Instant::now() + interval));
            loop {
                let is_settled = async {
                    match again {
                        Some(again) => sleep_until(again).await,
                        None => pending().await,
                    }
                };
                tokio::select! {
                    biased;
                    Some((project, disks)) = answers.recv() => {
                        asked.remove(&project);
                        if self.measure_project(&project.0, disks, &mut stuck).await {
                            again = Some(Instant::now() + settled);
                        }
                    }
                    () = is_settled => {
                        again = None;
                        break;
                    }
                    () = &mut next => break,
                    () = self.0.reclaimed.notified() => break,
                    _ = ended.changed() => break,
                }
            }
        }
    }

    /// Measures what is due in `project`, one worktree after the other. If one of its `disks` stops
    /// to answer, this gives up on everything with the same ones until it answers again. Returns
    /// whether a number is [early](Measure::is_early).
    async fn measure_project(
        &self,
        project: &ProjectName,
        disks: Disks,
        stuck: &mut Stuck<Disks>,
    ) -> bool {
        let (this, name) = (self.clone(), project.clone());
        let look =
            move |go_on: &mut dyn FnMut() -> bool| this.to_measure(&name, SystemTime::now(), go_on);
        let due = stuck.run(disks, project, look).await;
        let mut is_early = false;
        for place in due.unwrap_or_default() {
            let (this, name) = (self.clone(), project.clone());
            let work =
                move |go_on: &mut dyn FnMut() -> bool| this.measure_now(&name, &place, go_on);
            // Without an answer, the number from before stays.
            is_early |= stuck.run(disks, project, work).await.unwrap_or_default();
        }
        is_early
    }

    fn registered(&self) -> Vec<Project> {
        let registry = Registry::load(&self.0.nook).unwrap_or_else(|error| {
            tracing::error!(error = describe(&error), "could not read the projects");
            Registry::default()
        });
        registry.projects().collect()
    }

    /// Looks which worktrees of `project` are there, unless `go_on` ends that. Returns those that
    /// are to be measured at `now`.
    fn to_measure(
        &self,
        project: &ProjectName,
        now: SystemTime,
        go_on: &mut dyn FnMut() -> bool,
    ) -> Vec<Place> {
        // Opening the database would make one.
        if !self.0.nook.database(project).exists() {
            return Vec::new();
        }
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
                // Somebody has put it elsewhere. That is not measured.
                && !task.worktree.is_symlink()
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

    /// Measures the worktree `at` a place, unless `go_on` or a run of the task ends that. A number
    /// from while Nook removes output there does not count. Returns whether there is a new one that
    /// is [early](Measure::is_early).
    fn measure_now(
        &self,
        project: &ProjectName,
        at: &Place,
        go_on: &mut dyn FnMut() -> bool,
    ) -> bool {
        let task = &at.task;
        let key = (project.clone(), task.id);
        let Some(removed) = self.with_measures(|measures| measures.removed(&key)) else {
            return false;
        };
        let measured_at = SystemTime::now();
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
            return false;
        };
        let is_known = outputs.is_ok() && measured.output.is_complete;
        let disk = DiskUse {
            bytes: measured.all.bytes,
            is_complete: measured.all.is_complete,
            reclaimable_bytes: is_known.then_some(measured.output.bytes),
            measured_at,
        };
        let mut measure = Measure {
            which: at.which,
            identity: at.identity,
            runs: task.runs,
            disk,
            is_early: measured.is_early,
            shared: Arc::new(measured.shared),
        };
        self.with_measures(|measures| {
            if measures.removed(&key) != Some(removed) {
                return false;
            }
            let last = measures.last(&key, at.which);
            let is_second = last.is_some_and(|last| last.is_early && last.runs == task.runs);
            measure.is_early &= !is_second;
            let is_early = measure.is_early;
            measures.last.insert(key, measure);
            is_early
        })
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

    /// To be called before output is removed from the worktree of task `id`. It has no number from
    /// now on. Once the [`Removal`] is dropped, it is measured again if anything is gone, and has
    /// its last number again if not.
    pub(super) fn begin_removal(&self, project: &ProjectName, id: TaskId) -> Removal<'_> {
        let key = (project.clone(), id);
        self.with_measures(|measures| {
            measures.removals.entry(key.clone()).or_default().0 += 1;
        });
        Removal {
            scheduler: self,
            key,
            is_gone: false,
        }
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
