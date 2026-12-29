//! Looking for conflicts between tasks while their agents work, see [`crate::conflicts`].
//!
//! Nook looks at a project at intervals while an agent works there, and once when one has ended. It
//! starts no Git if nothing has changed since a look that found out everything, which only the memory
//! and the store say. So a base branch that alone has moved is seen by the next look that something
//! else causes.
//!
//! No step of a task waits for a look, and it takes no slot. One at a time goes on in each project, on
//! a thread of its own. Git has a limit there, and so have all of them together. What a disk that is
//! away holds up longer than that is given up: nothing is claimed about the project then, and nobody
//! looks at it again until the thread is back. Once the daemon stops, the Git that runs is killed.

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use tokio::runtime::Handle;
use tokio::sync::{Notify, watch};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::{MissedTickBehavior, timeout};

use super::Scheduler;
use crate::Error;
use crate::activity::Watch;
use crate::config::load_project;
use crate::conflicts::look::{Look, Own, ROOM, Subject};
use crate::conflicts::{Changes, FoundConflicts, Merges, Signs, TaskConflicts, is_due, signs};
use crate::error::describe;
use crate::git::limit::{Limit, Stop, limited};
use crate::left::recorded::RecordedLeft;
use crate::prepared::made::LeftOut;
use crate::private;
use crate::project::ProjectName;
use crate::recovery::ensure_over;
use crate::store::EventStore;
use crate::task::{Task, TaskId};
use crate::task_git::{file_error, remove_dir};

/// How long a look may take.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// One Git.
    git: Duration,
    /// All of them.
    all: Duration,
    /// Everything, also what is no Git. Nothing is claimed after that.
    patience: Duration,
}

const LIMITS: Limits = Limits {
    git: Duration::from_secs(30),
    all: Duration::from_mins(4),
    patience: Duration::from_mins(10),
};

/// What was found in each project.
pub(crate) type AllFound = HashMap<ProjectName, Arc<FoundConflicts>>;

/// What the looks and those who want to know of them share.
#[derive(Debug, Default)]
pub(crate) struct Looks {
    /// The projects in which nobody has looked since [`Self::look_at`].
    ended: Mutex<BTreeSet<ProjectName>>,
    /// Wakes the one that looks.
    wake: Notify,
    found: watch::Sender<AllFound>,
    /// Since when the agents that have ended did nothing. One that can have left something that still
    /// runs is missing, and so is one that ended under an earlier daemon.
    rested: Mutex<HashMap<(ProjectName, TaskId), SystemTime>>,
    /// Ends all of them with the daemon.
    stop: Arc<Stop>,
}

impl Looks {
    /// Has `project` looked at soon, because an agent has ended there or a task has got a commit.
    pub(crate) fn look_at(&self, project: &ProjectName) {
        self.ended().insert(project.clone());
        self.wake.notify_one();
    }

    /// Has `project` [looked at](Self::look_at) once the returned value is dropped, and keeps then what
    /// `watch` says of the agent of its `task`. An agent can end in many ways, and none of them is
    /// forgotten so.
    pub(crate) fn look_after<'a>(
        &'a self,
        project: &'a ProjectName,
        task: TaskId,
        watch: &'a Watch,
    ) -> LookAfter<'a> {
        LookAfter {
            looks: self,
            project,
            task,
            watch,
        }
    }

    /// Kills the Git of every look, and lets no other start.
    pub(super) fn stop(&self) {
        self.stop.stop();
    }

    fn ended(&self) -> MutexGuard<'_, BTreeSet<ProjectName>> {
        self.ended.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn rested(&self) -> MutexGuard<'_, HashMap<(ProjectName, TaskId), SystemTime>> {
        self.rested.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell(&self, project: &ProjectName, found: FoundConflicts) {
        self.found.send_modify(|all| {
            all.insert(project.clone(), Arc::new(found));
        });
    }
}

/// See [`Looks::look_after`].
pub(crate) struct LookAfter<'a> {
    looks: &'a Looks,
    project: &'a ProjectName,
    task: TaskId,
    watch: &'a Watch,
}

impl Drop for LookAfter<'_> {
    fn drop(&mut self) {
        let agent = (self.project.clone(), self.task);
        match self.watch.rests_since() {
            Some(since) => self.looks.rested().insert(agent, since),
            None => self.looks.rested().remove(&agent),
        };
        self.looks.look_at(self.project);
    }
}

/// What the next look at a project needs of the last one.
#[derive(Debug, Clone, Default)]
struct Last {
    /// `None` if something could not be found out. It may be known the next time, also if no task has
    /// changed by then: Git may have been too slow only because the machine was busy.
    signs: Option<Signs>,
    merges: Merges,
}

/// The directory of one look. Deleted on drop.
struct Dir(PathBuf);

impl Dir {
    fn create(path: PathBuf) -> Result<Self, Error> {
        // Left if the last one could not be deleted.
        remove_dir(&path)?;
        private::create_dir(&path).map_err(|error| file_error(&path, &error))?;
        Ok(Self(path))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        if let Err(error) = remove_dir(&self.0) {
            tracing::warn!(%error, "could not delete the directory of a look for conflicts");
        }
    }
}

impl Scheduler {
    /// Looks at each project in which an agent works, each time `interval` has passed, and once when
    /// one has ended. Never returns.
    pub(crate) async fn look_for_conflicts(self, interval: Duration) {
        self.look_within(interval, LIMITS).await;
    }

    async fn look_within(self, interval: Duration, limits: Limits) {
        let looks = &self.0.conflicts;
        let mut last: HashMap<ProjectName, Option<Last>> = HashMap::new();
        let mut going_on = JoinSet::new();
        let mut busy = BTreeSet::new();
        let mut rounds = tokio::time::interval(interval);
        rounds.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // The first one comes at once.
        rounds.tick().await;
        loop {
            let mut due = BTreeMap::new();
            tokio::select! {
                () = looks.wake.notified() => {}
                _ = rounds.tick() => {
                    due.extend(self.projects_at_work().into_iter().map(|project| (project, false)));
                }
                Some(done) = going_on.join_next() => {
                    // A panic of the look itself is one of its results.
                    if let Ok((project, found)) = done {
                        busy.remove(&project);
                        last.insert(project, found);
                    }
                }
            }
            // The others stay until their look is over.
            looks.ended().retain(|project| {
                let is_busy = busy.contains(project);
                if !is_busy {
                    due.insert(project.clone(), true);
                }
                is_busy
            });
            for (project, is_end) in due {
                if busy.insert(project.clone()) {
                    let last = last.remove(&project).flatten();
                    going_on.spawn(
                        self.clone()
                            .look_for_conflicts_in(project, is_end, last, limits),
                    );
                }
            }
        }
    }

    /// The projects in which something runs. Nothing is read for it.
    fn projects_at_work(&self) -> BTreeSet<ProjectName> {
        let running = self.running();
        let controls = running.iter().flat_map(|running| running.controls.keys());
        controls.map(|(project, _)| project.clone()).collect()
    }

    /// Since when the agent of `task`, which works or has ended, and all that the task has started have
    /// done nothing. `None` if something of it can still run, see [`Watch::rests_since`]. This blocks.
    fn rests_since(
        &self,
        project: &ProjectName,
        store: &EventStore,
        task: &Task,
    ) -> Option<SystemTime> {
        let agent = (project.clone(), task.id);
        let of_run = {
            let running = self.running();
            let controls = running.as_ref()?.controls.get(&agent);
            controls.map(|controls| controls.terminal.watch.rests_since())
        };
        let since = if let Some(since) = of_run {
            since?
        } else {
            let since = self.0.conflicts.rested().get(&agent).copied()?;
            // It can be that nobody could stop the agent.
            ensure_over(task, store.history(task.id).ok()?.process_group).ok()?;
            since
        };
        let left = RecordedLeft::of_task(store, task.id).ok()?;
        let runs = Handle::current().block_on(left.may_still_run(task));
        runs.is_ok_and(|runs| !runs).then_some(since)
    }

    /// Looks at `project` if that is due, and tells what was found. Returns what the next look needs.
    async fn look_for_conflicts_in(
        self,
        project: ProjectName,
        is_end: bool,
        last: Option<Last>,
        limits: Limits,
    ) -> (ProjectName, Option<Last>) {
        let began = SystemTime::now();
        let (this, name) = (self.clone(), project.clone());
        let mut look =
            spawn_blocking(move || (this.compare(&name, is_end, last.as_ref(), limits), last));
        let looks = &self.0.conflicts;
        let failed = |why| looks.tell(&project, FoundConflicts::failed(began, why));
        let Ok(done) = timeout(limits.patience, &mut look).await else {
            failed("the look takes too long".to_owned());
            // Nobody else may look meanwhile. What it finds is too old to be told.
            let _ = look.await;
            return (project, None);
        };
        let last = match done {
            Ok((Ok(Some((found, next))), _)) => {
                looks.tell(&project, found);
                Some(next)
            }
            // Nothing has changed.
            Ok((Ok(None), last)) => last,
            Ok((Err(error), last)) => {
                let why = describe(&error);
                tracing::warn!(
                    project = project.as_str(),
                    error = why,
                    "could not look for conflicts"
                );
                failed(why);
                // The next look is due whatever has changed, and what was found of the pairs holds.
                last.map(|last| Last {
                    signs: None,
                    ..last
                })
            }
            Err(_) => {
                failed("Nook has made a mistake, see its log".to_owned());
                None
            }
        };
        (project, last)
    }

    /// Compares the tasks of `project` if that is due. This blocks.
    fn compare(
        &self,
        project: &ProjectName,
        is_end: bool,
        last: Option<&Last>,
        limits: Limits,
    ) -> Result<Option<(FoundConflicts, Last)>, Error> {
        let store = self.open_store(project)?;
        let tasks = by_id(store.tasks()?);
        let signs = signs(&tasks, |task| self.rests_since(project, &store, task));
        let before = last.and_then(|last| last.signs.as_ref());
        if !is_due(before, &signs, is_end) {
            return Ok(None);
        }
        let (began, now) = (Instant::now(), SystemTime::now());
        let dir = Dir::create(self.0.nook.conflicts(project))?;
        let limit = Limit {
            each: limits.git,
            until: began + limits.all,
            stop: self.0.conflicts.stop.clone(),
            printed: dir.0.clone(),
        };
        let (found, started) = limited(limit, || {
            let (registered, loaded) = load_project(&self.0.nook, project)?;
            let subject = |task: &Task| {
                let changes = match Changes::of(task) {
                    Changes::Nothing => return None,
                    changes => changes,
                };
                Some((
                    task.id,
                    subject(&store, task, changes, &loaded.config.worktree),
                ))
            };
            let look = Look {
                repo: &registered.git_dir,
                dir: &dir.0,
                base: loaded.base_branch(),
                tasks: &tasks,
                subjects: tasks.values().filter_map(subject).collect(),
                signs: &signs,
                room: ROOM,
            };
            let none = Merges::default();
            look.run(now, last.map_or(&none, |last| &last.merges))
        });
        let millis = began.elapsed().as_millis();
        let (project, tasks) = (project.as_str(), signs.len());
        tracing::debug!(project, tasks, started, millis, "looked for conflicts");
        let (found, merges) = found?;
        let signs = found.not_known.is_empty().then_some(signs);
        Ok(Some((found, Last { signs, merges })))
    }

    /// What was found in every project.
    pub(crate) fn found_conflicts(&self) -> watch::Receiver<AllFound> {
        self.0.conflicts.found.subscribe()
    }

    /// What is known about the conflicts of the task `id` of `project` with the others in `store`.
    pub(super) fn conflicts_of(
        &self,
        project: &ProjectName,
        store: &EventStore,
        id: TaskId,
    ) -> Result<Option<TaskConflicts>, Error> {
        let found = self.0.conflicts.found.borrow().get(project).cloned();
        Ok(found.unwrap_or_default().of(id, &by_id(store.tasks()?)))
    }
}

fn by_id(tasks: Vec<Task>) -> BTreeMap<TaskId, Task> {
    tasks.into_iter().map(|task| (task.id, task)).collect()
}

/// What to compare of `task`, which has these `changes`. `config` counts if its own is not recorded.
fn subject(
    store: &EventStore,
    task: &Task,
    changes: Changes<'_>,
    config: &crate::config::Worktree,
) -> Result<Subject, Error> {
    let history = store.history(task.id)?;
    Ok(Subject {
        changes: match changes {
            Changes::In(commit) => Own::Commit(commit.to_owned()),
            _ => Own::Worktree {
                path: task.worktree.clone(),
                branch: task.branch.clone(),
                left_out: LeftOut::new(
                    history.worktree().unwrap_or(config),
                    history.placed.as_ref(),
                ),
            },
        },
        start: history.base_commit,
    })
}
