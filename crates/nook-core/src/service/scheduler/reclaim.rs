//! The directories are those in `worktree.reclaim` of the `nook.toml`. The next run makes them
//! again. What Git does not ignore stays.

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use tokio::task::spawn_blocking;
use tokio::time::sleep;

use super::Scheduler;
use crate::Error;
use crate::records::config::{Config, Worktree, load_project};
use crate::records::store::EventStore;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId, TaskState};
use crate::repository::prepared;
use crate::repository::project::{ProjectName, Registry};
use crate::repository::task_git::TaskGit;
use crate::run::recovery::ensure_over;
use crate::run::worktree::reclaim::{Moved, Output};
use crate::system::error::describe;
use crate::system::lock::ProjectLock;
use crate::system::private;
use crate::system::task_dir::{self, trash::Trash};
use nook_protocol::event::Event;

/// How long a person who retries a task that passed still finds its output.
const AFTER_PASSED: Duration = Duration::from_hours(1);

/// The same for a task that waits for a decision or failed. A person often goes on with it.
const AFTER_OTHERS: Duration = Duration::from_hours(24);

#[derive(Debug)]
struct Idle {
    /// The lowest group goes first if the disk is full.
    group: u8,
    since: SystemTime,
    project: ProjectName,
    id: TaskId,
}

impl Idle {
    /// Output can be unused also with enough room on the disk.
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

/// The groups are those of [`Idle::group`]. `None` if the output has to stay. A task that is in a
/// conversation, or whose pull request is being fixed, is queued or active.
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

/// A decision of the user is no step.
fn idle_since(store: &EventStore, task: &Task) -> Result<SystemTime, Error> {
    let events = store.events(task.id)?;
    let ended = events.iter().rev().find(|recorded| {
        matches!(&recorded.event, Event::StateChanged(change)
            if change.from.is_active() && !change.to.is_active())
    });
    Ok(ended.map_or(task.state_since, |recorded| recorded.recorded_at))
}

impl Scheduler {
    /// Looks now and each time `interval` has passed.
    pub(crate) async fn reclaim_unused(self, interval: Duration, clock: fn() -> SystemTime) {
        loop {
            let this = self.clone();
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

    /// It does not matter how long ago the last step of a task ended: this is for a disk that is
    /// almost full while a task waits for room. The order is that of the groups, and the oldest
    /// first in each. It must be called where it may block.
    pub fn reclaim_until(&self, mut is_enough: impl FnMut() -> bool) {
        for idle in self.idle_tasks() {
            // Output that somebody can still use must not go for space that is about to be free.
            self.delete_gone();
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

    fn idle_tasks(&self) -> Vec<Idle> {
        let registry = Registry::load(&self.0.nook).unwrap_or_else(|error| {
            tracing::error!(error = describe(&error), "could not read the projects");
            Registry::default()
        });
        let mut idle = Vec::new();
        for project in registry.projects().map(|project| project.name) {
            if self.look_for_database(&project) != Some(true) {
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

    /// Does nothing if somebody has gone on with the task meanwhile, or if something of it may still
    /// run. It must be called where [`ensure_over`] can be. Returns the directories that
    /// are gone.
    pub(super) fn reclaim(&self, project: &ProjectName, id: TaskId) -> Result<Vec<PathBuf>, Error> {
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
        // What an earlier daemon left there, such as a teardown, can need the output. Another look
        // comes later.
        if ensure_over(&task, history.process_group.clone()).is_err() {
            return Ok(Vec::new());
        }
        let (settings, kept) = settings_and_kept(&history, &loaded.config);
        // Until the worktree is made, somebody else can have a directory with its path. A person
        // can also have removed it.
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
        let dirs = loaded.config.reclaim.iter();
        for (git, dir) in dirs.filter_map(|dir| Some((git.as_ref()?, dir))) {
            let Some(output) = Output::find(git, dir, &kept)? else {
                continue;
            };
            if settings.setup.is_some() {
                // Before it is gone, so that Nook can be killed at any time.
                note_setup(&nook.setup_again(project, id), dir)?;
            }
            let (moved, compared) = output.move_to(&mut trash)?;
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
        // The task can go on while the output is deleted. The index of the next run has the same
        // path as that of `git`, so that one goes first.
        drop(git);
        drop(lock);
        trash.delete()?;
        Ok(removed)
    }
}

/// The settings are those of the first run, which prepared the worktree. The paths are those that
/// Nook put there and that nothing makes again.
fn settings_and_kept<'a>(history: &'a History, config: &'a Config) -> (&'a Worktree, Vec<PathBuf>) {
    let settings = history.worktree().unwrap_or(&config.worktree);
    let mut kept: Vec<PathBuf> = prepared::paths(settings).collect();
    if let Some(placed) = &history.placed {
        kept.extend(placed.copied.iter().map(|file| file.path.clone()));
        kept.extend(placed.shared.iter().map(|link| link.path.clone()));
    }
    (settings, kept)
}

/// The note says that the setup has to run again. Nook cannot know what it has made, so this is
/// written for every directory.
fn note_setup(note: &Path, dir: &Path) -> Result<(), Error> {
    let why = format!("nook removes {}\n", dir.display());
    private::replace(note, why.as_bytes())
        .map_err(|error| Error::failed(format!("could not write {}", note.display()), error))
}
