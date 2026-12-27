//! Removing build output that no task needs any more, before the worktrees go.
//!
//! Which directories count is `worktree.reclaim` of the `nook.toml`. The next run makes them
//! again. The branch, the commits, and everything that Git does not ignore stay.

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use tokio::task::spawn_blocking;
use tokio::time::sleep;

use super::Scheduler;
use crate::Error;
use crate::config::{Config, Worktree, load_project};
use crate::error::describe;
use crate::event::Event;
use crate::lock::ProjectLock;
use crate::prepared;
use crate::private;
use crate::project::{ProjectName, Registry};
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId, TaskState};
use crate::task_dir::{self, trash::Trash};
use crate::task_git::TaskGit;
use crate::worktree::reclaim::{Moved, Output};

/// How long a person who retries a task that passed still finds its output.
const AFTER_PASSED: Duration = Duration::from_hours(1);

/// The same for a task that waits for a decision or failed. A person often goes on with it.
const AFTER_OTHERS: Duration = Duration::from_hours(24);

/// A task whose output nobody uses now.
#[derive(Debug)]
struct Idle {
    /// Whose output goes first if the disk is full. The lowest is the first.
    group: u8,
    /// When its last step ended.
    since: SystemTime,
    project: ProjectName,
    id: TaskId,
}

impl Idle {
    /// Whether the output counts as unused at `now`, also with enough room on the disk.
    fn is_unused(&self, now: SystemTime) -> bool {
        let limit = if self.group == 0 {
            AFTER_PASSED
        } else {
            AFTER_OTHERS
        };
        // The clock can have been set back.
        now.duration_since(self.since)
            .is_ok_and(|idle| idle >= limit)
    }
}

/// The group of a task in `state` in [`Idle::group`], or `None` if its output has to stay. A
/// task that is in a conversation, or whose pull request is being fixed, is queued or active.
fn group(state: TaskState) -> Option<u8> {
    match state {
        TaskState::Passed => Some(0),
        TaskState::Failed | TaskState::Error => Some(1),
        TaskState::NeedsReview => Some(2),
        TaskState::Waiting
        | TaskState::Queued
        | TaskState::Preparing
        | TaskState::Running
        | TaskState::Verifying
        | TaskState::Cleaned
        | TaskState::Dropped
        | TaskState::Merged => None,
    }
}

/// When the last step of `task` ended. A decision of the user is no step, so approving a task
/// does not count.
fn idle_since(store: &EventStore, task: &Task) -> Result<SystemTime, Error> {
    let events = store.events(task.id)?;
    let ended = events.iter().rev().find(|recorded| {
        matches!(&recorded.event, Event::StateChanged(change)
            if change.from.is_active() && !change.to.is_active())
    });
    Ok(ended.map_or(task.state_since, |recorded| recorded.recorded_at))
}

impl Scheduler {
    /// Removes output that counts as unused by the `clock`, now and then again each time
    /// `interval` has passed.
    pub(crate) async fn reclaim_unused(self, interval: Duration, clock: fn() -> SystemTime) {
        loop {
            let this = self.clone();
            // A panic is already reported by the panic hook.
            let _ = spawn_blocking(move || this.reclaim_unused_at(clock())).await;
            sleep(interval).await;
        }
    }

    fn reclaim_unused_at(&self, now: SystemTime) {
        for idle in self.idle_tasks() {
            if idle.is_unused(now) {
                self.reclaim_or_log(&idle);
            }
        }
    }

    /// Removes the output of tasks that nobody uses now, however long ago their last step
    /// ended, until `is_enough` says so. The tasks that passed come first, then those that
    /// failed, and then those that wait for a decision, and the oldest first in each group.
    ///
    /// This is for a disk that is almost full while a task waits for room. It must be called
    /// where it may block.
    pub fn reclaim_until(&self, mut is_enough: impl FnMut() -> bool) {
        for idle in self.idle_tasks() {
            if is_enough() {
                return;
            }
            self.reclaim_or_log(&idle);
        }
    }

    fn reclaim_or_log(&self, Idle { project, id, .. }: &Idle) {
        match self.reclaim(project, *id) {
            Ok(removed) if removed.is_empty() => {}
            Ok(removed) => {
                tracing::info!(%project, task = %id, ?removed, "removed unused output");
            }
            Err(error) => {
                let error = describe(&error);
                tracing::warn!(%project, task = %id, error, "could not remove unused output");
            }
        }
    }

    /// The tasks of every project that nobody uses now, in the order of
    /// [`reclaim_until`](Self::reclaim_until).
    fn idle_tasks(&self) -> Vec<Idle> {
        let registry = Registry::load(&self.0.nook).unwrap_or_else(|error| {
            tracing::error!(error = describe(&error), "could not read the projects");
            Registry::default()
        });
        let mut idle = Vec::new();
        for project in registry.projects().map(|project| project.name) {
            // Opening it would make one.
            if !self.0.nook.database(&project).exists() {
                continue;
            }
            match self.idle_tasks_of(&project) {
                Ok(tasks) => idle.extend(tasks),
                Err(error) => {
                    let error = describe(&error);
                    tracing::warn!(%project, error, "could not look for unused output");
                }
            }
        }
        idle.sort_by_key(|idle| (idle.group, idle.since));
        idle
    }

    fn idle_tasks_of(&self, project: &ProjectName) -> Result<Vec<Idle>, Error> {
        let (_, loaded) = load_project(&self.0.nook, project)?;
        let store = self.open_store(project)?;
        let has_output = |task: &Task| {
            let mut dirs = loaded.config.reclaim.iter();
            dirs.any(|dir| task.worktree.join(dir).is_dir())
                || Trash::is_left(&self.0.nook.task_tmp(project, task.id))
        };
        let tasks = store.tasks()?.into_iter();
        let idle = tasks.filter_map(|task| {
            let group = group(task.state).filter(|_| has_output(&task))?;
            Some(idle_since(&store, &task).map(|since| Idle {
                group,
                since,
                project: project.clone(),
                id: task.id,
            }))
        });
        idle.collect()
    }

    /// Removes the output of task `id` that the next run makes again, unless somebody has gone
    /// on with the task meanwhile. Returns the directories that are gone.
    pub(super) fn reclaim(&self, project: &ProjectName, id: TaskId) -> Result<Vec<PathBuf>, Error> {
        let removed = self.reclaim_now(project, id);
        // Also if it failed: it settles first what an earlier one left.
        self.look_at_kept(project);
        removed
    }

    fn reclaim_now(&self, project: &ProjectName, id: TaskId) -> Result<Vec<PathBuf>, Error> {
        let nook = &self.0.nook;
        let (registered, loaded) = load_project(nook, project)?;
        let store = self.open_store(project)?;
        // Only a holder of the lock starts another run of a task that has ended.
        let lock = ProjectLock::acquire(&nook.project_lock(project))?;
        let task = store.task(id)?;
        if group(task.state).is_none() || !self.is_over(project, id)? {
            return Ok(Vec::new());
        }
        let history = store.history(id)?;
        let (settings, kept) = settings_and_kept(&history, &loaded.config);
        // Until the worktree is made, somebody else can have a directory with its path. Then the
        // task ends before it has one. A person can also have removed it.
        let has_worktree = history.has_recorded_worktree() && task.worktree.is_dir();
        // An agent can have changed which repository the worktree says it is of.
        let index = nook.task_index(project, id);
        let git =
            has_worktree.then(|| TaskGit::reopen(id, &registered.git_dir, &task.worktree, index));
        let mut trash = Trash::new(&task_dir::create(nook, project, id)?)?;
        let git = match git.transpose() {
            Ok(git) => git,
            Err(error) => {
                trash.delete()?;
                return Err(error);
            }
        };
        let mut removed = Vec::new();
        let mut changing = None;
        let dirs = loaded.config.reclaim.iter();
        for (git, dir) in dirs.filter_map(|dir| Some((git.as_ref()?, dir))) {
            let Some(output) = Output::find(git, dir, &kept)? else {
                continue;
            };
            if settings.setup.is_some() {
                // Before it is gone, so that Nook can be killed at any time.
                note_setup(&nook.setup_again(project, id), dir)?;
            }
            let changing = changing.get_or_insert_with(|| self.begin_change(project, id));
            let (moved, compared) = output.move_to(&mut trash)?;
            changing.has_changed |= moved != Moved::Back;
            match moved {
                Moved::Out => removed.push(dir.clone()),
                Moved::Back => {}
                Moved::Beside(name) => tracing::warn!(
                    %project,
                    task = %id,
                    "{} is needed, but something new is in its place, so it is in {} now",
                    dir.display(),
                    dir.with_file_name(name).display()
                ),
                Moved::Kept { at, why } => {
                    tracing::warn!(
                        %project,
                        task = %id,
                        error = %why,
                        "{} is needed but could not get back into the worktree, so it is in {} now",
                        dir.display(),
                        at.display()
                    );
                }
            }
            compared?;
        }
        drop(changing);
        // The task can go on while the output is deleted. The index of the next run has the same
        // path as that of `git`, so that one goes first.
        drop(git);
        drop(lock);
        trash.delete()?;
        Ok(removed)
    }
}

/// The settings with which the worktree was prepared, which are those of the first run, and the
/// paths that Nook put there and that nothing makes again.
pub(super) fn settings_and_kept<'a>(
    history: &'a History,
    config: &'a Config,
) -> (&'a Worktree, Vec<PathBuf>) {
    let settings = history.worktree().unwrap_or(&config.worktree);
    let mut kept: Vec<PathBuf> = prepared::paths(settings).collect();
    if let Some(placed) = &history.placed {
        kept.extend(placed.copied.iter().map(|file| file.path.clone()));
        kept.extend(placed.shared.iter().map(|link| link.path.clone()));
    }
    (settings, kept)
}

/// Writes to the file `note` that the setup has to run again, because `dir` goes. Nook cannot
/// know what the setup has made, so this is written for every directory.
fn note_setup(note: &Path, dir: &Path) -> Result<(), Error> {
    let why = format!("nook removes {}\n", dir.display());
    private::replace(note, why.as_bytes())
        .map_err(|error| Error::failed(format!("could not write {}", note.display()), error))
}
