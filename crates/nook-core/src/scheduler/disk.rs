//! Measuring what the worktrees take on the disk, see [`crate::disk_use`].
//!
//! A worktree is measured after a run, which includes its gates, and never during one: the number
//! would be old at once, and the agent and the gates need the disk. That is also when Nook has
//! changed most. A person can change the worktree as well, so it is measured again once a day.
//! Nothing is measured because a client asks.
//!
//! A number hears in one of two ways of what Nook does in the worktree of a task that has ended:
//!
//! - Agents, conversations, gates, the setup, and an update from the base branch are all part of a
//!   run. So the number is old once the task has had [another one](Task::runs).
//! - Removing output and closing the task are not. Both hold a [`Changing`]. There is no number
//!   then, and a new one is measured right after that. Whatever else is to change a worktree
//!   without a run has to hold one too.
//!
//! Right after a run, files can still lack their blocks, see [`crate::worktree::measure`]. Then the
//! worktree is measured a second time as soon as they have to be there.
//!
//! One worktree is measured at a time, on a thread of its own, without a lock of the project. A
//! disk that is away can keep a thread for ever. Such a thread is left alone. The other worktrees on
//! that disk wait until it answers, and the projects on others go on. For the same reason, a request
//! never looks at a worktree: it gets what was found last, and what the events of the tasks say.
//! Whoever follows a project is told each time that this changes, so nobody has to ask again.
//!
//! The numbers are only in memory. They can be found out again at any time, and nobody knows what
//! has changed while no daemon ran.

mod stuck;
#[cfg(test)]
mod tests;

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::future::pending;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::Builder;
use std::time::{Duration, SystemTime};

use tokio::sync::{mpsc, watch};
use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep_until};

use self::stuck::Stuck;
use super::reclaim::settings_and_kept;
use super::{QueuePause, Scheduler};
use crate::Error;
use crate::config::load_project;
use crate::disk_use::{DiskUse, ProjectDiskUse, TaskDisk, WorktreesDisk};
use crate::error::describe;
use crate::prepared::normalized;
use crate::project::{Project, ProjectName, Registry};
use crate::store::EventStore;
use crate::task::{Task, TaskId};
use crate::task_dir;
use crate::task_git::TaskGit;
use crate::worktree::measure::{BURST, Pace, SETTLED, Shared, measure};
use crate::worktree::reclaim::can_go;
use crate::worktree::{self, Teardown};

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
pub(crate) struct Measures {
    /// Whether it was there the last time that somebody could tell.
    there: HashMap<Key, (Which, bool)>,
    /// The last number of each.
    last: HashMap<Key, Measure>,
    changes: HashMap<Key, Changes>,
    /// How often something in here may have changed for each project.
    revisions: HashMap<ProjectName, u64>,
}

/// What Nook does in a worktree without a run of the task.
#[derive(Debug, Default)]
struct Changes {
    /// How often it began that, and how often it ended it.
    begun: u64,
    ended: u64,
    /// How many runs the task had, and when, as the last number was measured that took the place of
    /// one which went because of that.
    replaced: Option<(u32, SystemTime)>,
}

/// Nook changes files in a worktree until this is dropped.
pub(super) struct Changing<'a> {
    scheduler: &'a Scheduler,
    key: Key,
    /// Whether anything may be different now. If not, the last number is still right.
    pub(super) has_changed: bool,
}

impl Drop for Changing<'_> {
    fn drop(&mut self) {
        self.scheduler.change_measures(&self.key.0, |measures| {
            let changes = measures.changes.entry(self.key.clone());
            changes.or_default().ended += 1;
            if self.has_changed {
                measures.last.remove(&self.key);
            }
        });
        // Output that can never be moved would be measured again and again.
        if self.has_changed {
            self.scheduler.0.changed_by_nook.notify_one();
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
    /// changes the worktree, so that nobody offers what goes.
    fn last(&self, key: &Key, which: Which) -> Option<&Measure> {
        self.changed(key)?;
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

    /// How often Nook has changed the worktree without a run, or `None` while it does.
    fn changed(&self, key: &Key) -> Option<u64> {
        let Some(Changes { begun, ended, .. }) = self.changes.get(key) else {
            return Some(0);
        };
        (begun == ended).then_some(*ended)
    }

    /// Whether the worktree of a task that had `runs` is to be measured `now`.
    fn is_due(&self, key: &Key, which: Which, runs: u32, now: SystemTime) -> bool {
        if let Some(last) = self.last(key, which) {
            return last.is_old(runs, now);
        }
        // Closing a merged task is tried again every minute, and each time it can fail after the
        // teardown. That does not happen again and again with a run in between.
        let replaced = self.changes.get(key).and_then(|it| it.replaced);
        replaced.is_none_or(|(had, at)| had != runs || has_passed(SHORTEST, at, now))
    }

    /// Another number than before if what is known of the worktrees of `project` may have changed.
    pub(crate) fn revision(&self, project: &ProjectName) -> u64 {
        self.revisions.get(project).copied().unwrap_or_default()
    }
}

/// Whether `limit` is over that began at `since`. The clock can have been set back, and then it is.
fn has_passed(limit: Duration, since: SystemTime, now: SystemTime) -> bool {
    !now.duration_since(since).is_ok_and(|age| age < limit)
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
        has_passed(limit, self.disk.measured_at, now)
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
    /// has [changed](Changing) one, and each time `interval` has passed. Never returns.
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
                    () = self.0.changed_by_nook.notified() => break,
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
            // This counts as a change also if nothing is new here. A person can have moved away what
            // Nook keeps of the task, and whoever follows the project is told of that then.
            let is_due = self.change_measures(project, |measures| {
                measures.note(&key, which, identity);
                measures.is_due(&key, which, task.runs, now)
            });
            if let Some(identity) = identity
                && is_due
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
    /// from while Nook [changes](Changing) it does not count. Returns whether there is a new one that
    /// is [early](Measure::is_early).
    fn measure_now(
        &self,
        project: &ProjectName,
        at: &Place,
        go_on: &mut dyn FnMut() -> bool,
    ) -> bool {
        let task = &at.task;
        let key = (project.clone(), task.id);
        let changed = self.0.measures.borrow().changed(&key);
        let Some(changed) = changed else {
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
        self.change_measures(project, |measures| {
            if measures.changed(&key) != Some(changed) {
                return false;
            }
            let last = measures.last(&key, at.which);
            let is_second = last.is_some_and(|last| last.is_early && last.runs == task.runs);
            measure.is_early &= !is_second;
            if last.is_none()
                && let Some(changes) = measures.changes.get_mut(&key)
            {
                changes.replaced = Some((task.runs, measured_at));
            }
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

    /// To be called before Nook changes files in the worktree of task `id` without a run. It has no
    /// number from now on. Once the [`Changing`] is dropped, it is measured again if anything has
    /// changed, and has its last number again if not.
    pub(super) fn begin_change(&self, project: &ProjectName, id: TaskId) -> Changing<'_> {
        let key = (project.clone(), id);
        self.change_measures(project, |measures| {
            measures.changes.entry(key.clone()).or_default().begun += 1;
        });
        Changing {
            scheduler: self,
            key,
            has_changed: false,
        }
    }

    /// Does `close`, which closes task `id` with this `teardown` or refuses to. No queued task of
    /// the project starts meanwhile, and the worktree is not measured.
    pub(super) fn closing<T>(
        &self,
        teardown: &Teardown<'_>,
        id: TaskId,
        close: impl FnOnce() -> T,
    ) -> T {
        let _pause = QueuePause::new(self, teardown.project);
        let mut changing = self.begin_change(teardown.project, id);
        // That is so if it panics.
        changing.has_changed = true;
        let closed = close();
        changing.has_changed = teardown.has_begun.load(Ordering::Relaxed);
        closed
    }

    /// What this worktree of task `id` took on the disk when it was measured last.
    pub(super) fn disk_use(
        &self,
        project: &ProjectName,
        id: TaskId,
        which: Which,
    ) -> Option<DiskUse> {
        let key = (project.clone(), id);
        let measures = self.0.measures.borrow();
        Some(measures.last(&key, which)?.disk.clone())
    }

    /// What is known of the worktrees of every project. The receiver is told when that changes.
    pub(crate) fn measures(&self) -> watch::Receiver<Measures> {
        self.0.measures.subscribe()
    }

    /// What is known of the worktrees of `project`, for whoever follows it.
    ///
    /// # Errors
    ///
    /// Fails if the event store cannot be read.
    pub(crate) async fn worktrees_disk(
        &self,
        project: &ProjectName,
    ) -> Result<WorktreesDisk, Error> {
        let name = project.clone();
        self.blocking(move |this| {
            let found = with_worktree(&this.open_store(&name)?)?;
            let mut tasks = BTreeMap::new();
            for (task, which) in &found {
                let known = TaskDisk {
                    disk: this.disk_use(&name, task.id, *which),
                    ..TaskDisk::unknown(task.id)
                };
                if known.disk.is_some() {
                    tasks.insert(task.id, known);
                }
            }
            // It is where the database is, and not on the disk of a worktree, which can be away.
            for (id, kept) in task_dir::kept_of_all(&this.0.nook, &name) {
                let task = tasks.entry(id).or_insert_with(|| TaskDisk::unknown(id));
                task.kept_output = kept;
            }
            Ok(WorktreesDisk {
                tasks: tasks.into_values().collect(),
                all: this.sum_of(&name, found),
            })
        })
        .await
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
            let known = {
                let measures = self.0.measures.borrow();
                let last = measures.last(&key, which).cloned();
                measures.is_there(&key, which).then_some(last)
            };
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

    /// Does `change`, which is about worktrees of `project`. Every change goes through here, so that
    /// whoever follows the project is told.
    fn change_measures<T>(
        &self,
        project: &ProjectName,
        change: impl FnOnce(&mut Measures) -> T,
    ) -> T {
        let mut result = None;
        self.0.measures.send_modify(|measures| {
            *measures.revisions.entry(project.clone()).or_default() += 1;
            result = Some(change(measures));
        });
        result.expect("the change is done at once")
    }
}
