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
//! - Removing output and closing the task are not. Both hold a [`Changing`] from right before the
//!   first file can go. There is no number then, and a new one is measured right after that.
//!   Whatever else is to change a worktree without a run has to hold one too.
//!
//! Right after a run, files can still lack their blocks, see [`crate::worktree::measure`]. Then the
//! worktree is measured a second time as soon as they have to be there.
//!
//! One worktree is measured at a time, on a thread of its own, without a lock of the project. A
//! disk that is away can keep a thread for ever. Such a thread is left alone. The other worktrees on
//! that disk wait until it answers, and the projects on others go on. For the same reason, a request
//! never looks at a worktree: it gets what was found last, and what the events of the tasks say.
//! Whoever follows a project is told each time that this changes, so nobody has to ask again. The
//! [revision](Measures::revision) says that it has, and only then is anything added up.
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
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::Builder;
use std::time::{Duration, SystemTime};

use tokio::sync::{mpsc, watch};
use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep_until};

use self::stuck::Stuck;
use super::reclaim::settings_and_kept;
use super::{QueuePause, Scheduler};
use crate::Error;
use crate::config::{LoadedConfig, load_project};
use crate::disk_use::{DiskUse, ProjectDiskUse, TaskDisk, WorktreesDisk};
use crate::error::describe;
use crate::event::{Event, RecordedEvent};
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
    /// What Nook [keeps](task_dir::kept_of_all) of the tasks of each project, as of the last look.
    kept: HashMap<ProjectName, Vec<(TaskId, Vec<PathBuf>)>>,
    /// Goes up each time that something changes in here which a client is told.
    revision: u64,
    /// What it was when that happened last to each project.
    revisions: HashMap<ProjectName, u64>,
}

/// What Nook does in a worktree without a run of the task.
#[derive(Debug, Default)]
struct Changes {
    /// How often it began that, and how often it ended it.
    begun: u64,
    ended: u64,
    /// How many runs the task had, and when, as the last measure began that was to take the place
    /// of a number which went because of that. It counts also if nothing came of it.
    replaced: Option<(u32, SystemTime)>,
}

/// What was added up last for whoever follows a project.
#[derive(Debug)]
pub(super) struct Added {
    /// [`Measures::revision`] and the last event as of then.
    revision: u64,
    last: Option<RecordedEvent>,
    disk: Arc<WorktreesDisk>,
}

/// One for each project. The inner one is locked while somebody adds up.
pub(super) type AllAdded = Mutex<HashMap<ProjectName, Arc<Mutex<Option<Added>>>>>;

/// How many events since the last sum are looked at before all is added up again.
const FEW_EVENTS: usize = 256;

/// Whether `event` can add a worktree or remove one, or change which task has it. No other event
/// changes what [`WorktreesDisk`] says: the numbers and the kept output are in [`Measures`].
pub(crate) fn moves_worktree(event: &Event) -> bool {
    match event {
        Event::StateChanged(change) => change.from.is_closed() != change.to.is_closed(),
        Event::WorktreeCreated(_) | Event::Replanned(_) => true,
        _ => false,
    }
}

/// The events in `store` since the `last` one that was looked at, at most [`FEW_EVENTS`]. `None` if
/// they cannot be read or that one is not there, as in a new database that has taken the place of
/// another one.
fn events_since(store: &EventStore, last: Option<&RecordedEvent>) -> Option<Vec<RecordedEvent>> {
    let Some(last) = last else {
        return store.events_after(0, FEW_EVENTS).ok();
    };
    let mut events = store.events_after(last.seq - 1, FEW_EVENTS + 1).ok()?;
    if events.first() != Some(last) {
        return None;
    }
    events.remove(0);
    Some(events)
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
        self.scheduler.change_measures(|measures| {
            measures.change(&self.key, |measures| {
                let has_number = measures.last.contains_key(&self.key);
                let changes = measures.changes.entry(self.key.clone()).or_default();
                changes.ended += 1;
                if self.has_changed {
                    measures.last.remove(&self.key);
                } else if !has_number {
                    // This can have ended a measure, and the next one need not wait because of that.
                    changes.replaced = None;
                }
            });
        });
        // Also if nothing has changed: a look or a measure may have left it out meanwhile. If the
        // last number is back, it is not measured again because of that.
        self.scheduler.0.changed_by_nook.notify_one();
    }
}

impl Measures {
    /// Does `change`, which is about the worktree of `key`. Every such change goes through here. The
    /// revision goes up if a client is told something else after it.
    fn change<T>(&mut self, key: &Key, change: impl FnOnce(&mut Self) -> T) -> T {
        let before = self.told(key);
        let result = change(self);
        if self.told(key) != before {
            self.raise(&key.0);
        }
        result
    }

    /// Takes in what Nook keeps of the tasks of `project` now.
    fn keep(&mut self, project: &ProjectName, kept: Vec<(TaskId, Vec<PathBuf>)>) {
        let last = self.kept.entry(project.clone()).or_default();
        if *last != kept {
            *last = kept;
            self.raise(project);
        }
    }

    fn raise(&mut self, project: &ProjectName) {
        self.revision += 1;
        self.revisions.insert(project.clone(), self.revision);
    }

    /// All in here that decides what a client is told about the worktree of `key`.
    fn told(&self, key: &Key) -> impl PartialEq + use<> {
        // Without an entry, it is there exactly if the task is not closed.
        let there = self.there.get(key).copied();
        let there = there.filter(|(which, is_there)| *is_there == which.is_closed);
        let last = self.changed(key).and_then(|_| self.last.get(key));
        (there, last.map(|last| (last.which, last.disk.clone())))
    }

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

    /// Whether the worktree of a task that had `runs` is to be measured `now`. One that Nook changes
    /// is not. The end of that wakes the one that measures.
    fn is_due(&self, key: &Key, which: Which, runs: u32, now: SystemTime) -> bool {
        if self.changed(key).is_none() {
            return false;
        }
        if let Some(last) = self.last(key, which) {
            return last.is_old(runs, now);
        }
        // Closing a merged task is tried again every minute, and each time it can fail after the
        // teardown. That does not happen again and again with a run in between.
        let replaced = self.changes.get(key).and_then(|it| it.replaced);
        replaced.is_none_or(|(had, at)| had != runs || has_passed(SHORTEST, at, now))
    }

    /// Another number than before if what is known of the worktrees of `project` has changed.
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
        let mut seen = Vec::new();
        let mut paths = HashSet::new();
        for (task, which) in found {
            if !go_on() {
                break;
            }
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
            seen.push((task, which, identity));
        }
        // A person can have moved away what Nook keeps of a task.
        self.look_at_kept(project);
        // All at once, so that whoever follows the project is told once.
        let mut due = self.change_measures(|measures| {
            let mut due = Vec::new();
            for (task, which, identity) in seen {
                let key = (project.clone(), task.id);
                measures.change(&key, |measures| measures.note(&key, which, identity));
                if let Some(identity) = identity
                    && task.state.is_finished()
                    && measures.is_due(&key, which, task.runs, now)
                {
                    due.push(Place {
                        task,
                        which,
                        identity,
                    });
                }
            }
            due
        });
        // Somebody has put such a one elsewhere. That is not measured.
        due.retain(|place| !place.task.worktree.is_symlink());
        due
    }

    /// Measures the worktree `at` a place, unless `go_on`, a run of the task, or a
    /// [change](Changing) by Nook ends that. Returns whether there is a new number that is
    /// [early](Measure::is_early).
    fn measure_now(
        &self,
        project: &ProjectName,
        at: &Place,
        go_on: &mut dyn FnMut() -> bool,
    ) -> bool {
        let task = &at.task;
        // It fails once the daemon stops.
        let is_over = || self.is_over(project, task.id).unwrap_or(false);
        // The end of a run is recorded a moment before the run is over, which wakes the look again.
        // Nothing may count as a measure until then.
        if !is_over() {
            return false;
        }
        let key = (project.clone(), task.id);
        let measured_at = SystemTime::now();
        let changed = self.change_measures(|measures| {
            let changed = measures.changed(&key)?;
            // Now and not at the end, because this may never get there.
            if measures.last(&key, at.which).is_none()
                && let Some(changes) = measures.changes.get_mut(&key)
            {
                changes.replaced = Some((task.runs, measured_at));
            }
            Some(changed)
        });
        let Some(changed) = changed else {
            return false;
        };
        let counts = || self.0.measures.borrow().changed(&key) == Some(changed);
        let mut may_go_on = || go_on() && counts() && is_over();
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
        self.change_measures(|measures| {
            if measures.changed(&key) != Some(changed) {
                return false;
            }
            let last = measures.last(&key, at.which);
            let is_second = last.is_some_and(|last| last.is_early && last.runs == task.runs);
            measure.is_early &= !is_second;
            let is_early = measure.is_early;
            measures.change(&key, |measures| measures.last.insert(key.clone(), measure));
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
        self.change_measures(|measures| {
            measures.change(&key, |measures| {
                measures.changes.entry(key.clone()).or_default().begun += 1;
            });
        });
        Changing {
            scheduler: self,
            key,
            has_changed: false,
        }
    }

    /// Does `close`, which closes task `id` with the teardown that it gets, for which the settings
    /// are `loaded`, or refuses to. No queued task of the project starts meanwhile. The worktree has
    /// no number and is not measured from the moment on at which the teardown begins, and not
    /// before: a merged task that cannot be closed is tried again every minute.
    pub(super) fn closing<T>(
        &self,
        project: &ProjectName,
        id: TaskId,
        loaded: &LoadedConfig,
        close: impl FnOnce(Teardown<'_>) -> T,
    ) -> T {
        let _pause = QueuePause::new(self, project);
        let changing = OnceLock::new();
        let begins = || {
            changing.get_or_init(|| {
                let mut changing = self.begin_change(project, id);
                // Nobody knows how far it gets.
                changing.has_changed = true;
                changing
            });
        };
        let closed = close(self.teardown(project, id, loaded, &begins));
        self.look_at_kept(project);
        closed
    }

    /// Looks at what Nook keeps of the tasks of `project`, and tells whoever follows it if that has
    /// changed. To be called after everything that can move something there or remove it.
    pub(super) fn look_at_kept(&self, project: &ProjectName) {
        // Or what somebody else has read before this could be stored after it.
        let _alone = self
            .0
            .kept_look
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // It is where the database is, and not on the disk of a worktree, which can be away.
        let kept = task_dir::kept_of_all(&self.0.nook, project);
        self.change_measures(|measures| measures.keep(project, kept));
    }

    /// What Nook keeps of task `id` now. If that is not what whoever follows the project was told,
    /// this tells them, or else they would show both in turn.
    pub(super) fn kept_output(&self, project: &ProjectName, id: TaskId) -> Vec<PathBuf> {
        let kept = task_dir::kept(&self.0.nook, project, id.into());
        let is_known = {
            let measures = self.0.measures.borrow();
            let all = measures.kept.get(project).map_or_default(|all| &**all);
            let known = all.iter().find(|(of, _)| *of == id);
            known.map_or_default(|(_, known)| &**known) == kept
        };
        if !is_known {
            self.look_at_kept(project);
        }
        kept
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
    /// Adding it up reads every task and every shared file, so it is done once for all who want to
    /// know, and again only if something has changed. Must be called where it may block.
    ///
    /// # Errors
    ///
    /// Fails if the event store cannot be read.
    pub(crate) fn worktrees_disk(
        &self,
        project: &ProjectName,
    ) -> Result<Arc<WorktreesDisk>, Error> {
        let added = {
            let mut all = self.0.added.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(all.entry(project.clone()).or_default())
        };
        // Whoever comes meanwhile waits for this one.
        let mut added = added.lock().unwrap_or_else(PoisonError::into_inner);
        // Before anything is read, so that what changes meanwhile makes this one old.
        let revision = || self.0.measures.borrow().revision(project);
        let store = self.open_store(project)?;
        if let Some(added) = &mut *added
            && added.revision == revision()
            && let Some(mut events) = events_since(&store, added.last.as_ref())
            && events.len() < FEW_EVENTS
            && !events
                .iter()
                .any(|recorded| moves_worktree(&recorded.event))
        {
            added.last = events.pop().or(added.last.take());
            return Ok(Arc::clone(&added.disk));
        }
        // What is added up has to be what the revision is about.
        self.look_at_kept(project);
        let revision = revision();
        // Without the last event, because it cannot be read, all is added up again the next time.
        let before = store.last_seq()?.checked_sub(1);
        let last = before.and_then(|before| store.events_after(before, 1).ok()?.pop());
        let disk = Arc::new(self.add_up(project, with_worktree(&store)?));
        *added = Some(Added {
            revision,
            last,
            disk: Arc::clone(&disk),
        });
        Ok(disk)
    }

    /// Adds up what is known of the worktrees `found`, which are all of `project`.
    fn add_up(&self, project: &ProjectName, found: Vec<(Task, Which)>) -> WorktreesDisk {
        let mut tasks = BTreeMap::new();
        for (task, which) in &found {
            let known = TaskDisk {
                disk: self.disk_use(project, task.id, *which),
                ..TaskDisk::unknown(task.id)
            };
            if known.disk.is_some() {
                tasks.insert(task.id, known);
            }
        }
        let kept = self.0.measures.borrow().kept.get(project).cloned();
        for (id, kept) in kept.unwrap_or_default() {
            let task = tasks.entry(id).or_insert_with(|| TaskDisk::unknown(id));
            task.kept_output = kept;
        }
        #[cfg(test)]
        self.0.times_added.fetch_add(1, Ordering::SeqCst);
        WorktreesDisk {
            tasks: tasks.into_values().collect(),
            all: self.sum_of(project, found),
        }
    }

    /// What the worktrees of `project` take together, or `None` if they could not be found.
    pub(crate) async fn project_disk_use(&self, project: &ProjectName) -> Option<ProjectDiskUse> {
        let name = project.clone();
        let known = self.blocking(move |this| this.worktrees_disk(&name)).await;
        let known = known.inspect_err(|error| {
            let error = describe(error);
            tracing::warn!(%project, error, "could not find the worktrees");
        });
        Some(known.ok()?.all.clone())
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

    /// Does `change`. It wakes whoever follows a project only if a revision goes up because of it.
    fn change_measures<T>(&self, change: impl FnOnce(&mut Measures) -> T) -> T {
        let mut result = None;
        self.0.measures.send_if_modified(|measures| {
            let before = measures.revision;
            result = Some(change(measures));
            measures.revision != before
        });
        result.expect("the change is done at once")
    }
}
