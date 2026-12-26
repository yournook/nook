//! Finding what tasks and trials left behind, and removing it.
//!
//! What a task made outside of its worktree goes together with the worktree. That does not happen
//! if a person removes the worktree by hand, if the daemon is killed before it is done, or while a
//! server that the task started still needs its temporary files. So this looks for the rest later.
//!
//! It removes only what is Nook's and proved to be of a task that no longer needs anything: the
//! directory with the mark of the task, see [`crate::task_dir`], and the processes that
//! [`left::stop`](crate::left::stop) stops. Which tasks need nothing any more is the rule that
//! `formal/Nook/Cleaning.lean` proves.

#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::task::spawn_blocking;
use tokio::time::sleep;

use super::Scheduler;
use crate::Error;
use crate::error::describe;
use crate::left;
use crate::left::snapshot::Snapshot;
use crate::left::stop::Owner;
use crate::lock::ProjectLock;
use crate::project::{ProjectName, Registry};
use crate::task::{Task, TaskId, TaskState};
use crate::trial;
use crate::worktree::canonical;

/// A task that no longer needs what it made outside of its worktree.
struct Done {
    project: ProjectName,
    task: Task,
    /// To find its processes.
    owner: Owner,
}

/// Whether `task` can never use its temporary files and its processes again as they are. A task
/// that can be retried or rechecked keeps them as long as its worktree is there. If the person is
/// asked how to go on, because its conversation is gone, it keeps them too.
fn no_longer_needs(task: &Task) -> bool {
    match task.state {
        TaskState::Cleaned | TaskState::Dropped | TaskState::Merged => true,
        TaskState::Passed | TaskState::Failed | TaskState::Error => {
            task.before_resume.is_none() && is_gone(task)
        }
        TaskState::Waiting
        | TaskState::Queued
        | TaskState::Preparing
        | TaskState::Running
        | TaskState::Verifying
        | TaskState::NeedsReview => false,
    }
}

/// Whether nothing is at the path of the worktree. One that only cannot be looked up is not gone,
/// and neither is one below a link that leads nowhere, such as to a disk that is away.
fn is_gone(task: &Task) -> bool {
    let is_missing = |path: &Path| {
        let found = fs::symlink_metadata(path);
        found.is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    };
    let nearest = { task.worktree.ancestors() }.find(|path| !is_missing(path));
    nearest.is_some_and(|nearest| nearest != task.worktree && nearest.is_dir())
}

impl Scheduler {
    /// Looks for what was left behind now, each time a task was closed, and each time `interval`
    /// has passed since the last look.
    pub(crate) async fn remove_leftovers(self, interval: Duration) {
        loop {
            let this = self.clone();
            // A panic is already reported by the panic hook.
            let _ = spawn_blocking(move || this.remove_left_behind()).await;
            tokio::select! {
                () = sleep(interval) => {}
                () = self.0.closed.notified() => {}
            }
        }
    }

    /// Removes what tasks and trials of every project left behind and no longer need. The log says
    /// what, and how much space came free.
    ///
    /// Must be called where it may block, with a Tokio runtime.
    pub fn remove_left_behind(&self) {
        let mut done = Vec::new();
        for project in self.projects_with_files() {
            let log = |error: &Error| {
                let error = describe(error);
                tracing::warn!(%project, error, "could not look for what was left behind");
            };
            let _ = self.remove_left_by_trial(&project).inspect_err(log);
            done.extend(
                self.done_tasks(&project)
                    .inspect_err(log)
                    .unwrap_or_default(),
            );
        }
        if done.is_empty() {
            return;
        }
        let snapshot = Handle::current().block_on(Snapshot::take());
        // Without it, the directories still say where to look.
        let snapshot = snapshot
            .inspect_err(|error| tracing::warn!(%error, "could not list the processes"))
            .ok();
        for Done {
            project,
            task,
            owner,
        } in &done
        {
            let id = task.id;
            if let Some(snapshot) = &snapshot
                && is_gone(task)
            {
                let ids = snapshot.others_in(&canonical(&task.worktree), owner);
                if !ids.is_empty() {
                    tracing::info!(
                        %project, task = %id, ?ids,
                        "these work in a worktree that is gone, but nothing proves that the task \
                         started them, so they go on"
                    );
                }
            }
            let nook = &self.0.nook;
            // The agent can have deleted the first one.
            let files = [
                nook.task_tmp(project, id),
                nook.git_config_of_agent(project, id),
            ];
            let has_files = files.iter().any(|path| fs::symlink_metadata(path).is_ok());
            let has_processes = { snapshot.as_ref() }.is_some_and(|it| it.has_any_of(owner));
            if !has_files && !has_processes {
                continue;
            }
            if let Err(error) = self.remove_left_by_task(project, id) {
                let error = describe(&error);
                tracing::warn!(%project, task = %id, error, "could not remove what a task left");
            }
        }
    }

    /// The registered projects, and those that were removed but still have temporary files.
    fn projects_with_files(&self) -> BTreeSet<ProjectName> {
        let registry = Registry::load(&self.0.nook).unwrap_or_else(|error| {
            tracing::error!(error = describe(&error), "could not read the projects");
            Registry::default()
        });
        let mut projects: BTreeSet<_> = registry.projects().map(|project| project.name).collect();
        // There is none before the first task.
        let dirs = fs::read_dir(self.0.nook.tmp()).into_iter().flatten();
        let names = dirs.filter_map(|dir| dir.ok()?.file_name().into_string().ok());
        projects.extend(names.filter_map(|name| name.parse().ok()));
        projects
    }

    fn done_tasks(&self, project: &ProjectName) -> Result<Vec<Done>, Error> {
        // Opening it would make one.
        if !self.0.nook.database(project).exists() {
            return Ok(Vec::new());
        }
        let store = self.open_store(project)?;
        let mut named = store.processes_left()?;
        let done = store.tasks()?.into_iter().filter(no_longer_needs);
        let done = done.map(|task| {
            let named = named.remove(&task.id).unwrap_or_default();
            let temporary = self.0.nook.task_tmp(project, task.id);
            Done {
                project: project.clone(),
                owner: Owner::new(task.id.into(), &task.worktree, &temporary, named),
                task,
            }
        });
        Ok(done.collect())
    }

    /// Removes what is left of task `id`, unless somebody has gone on with it meanwhile.
    fn remove_left_by_task(&self, project: &ProjectName, id: TaskId) -> Result<(), Error> {
        let nook = &self.0.nook;
        let store = self.open_store(project)?;
        // Only a holder of the lock starts another run of a task that has ended.
        let _lock = ProjectLock::acquire(&nook.project_lock(project))?;
        let task = store.task(id)?;
        if no_longer_needs(&task) && self.is_over(project, id)? {
            let needed_by = left::remove::stop_left(nook, project, &store, &task);
            left::remove::remove_temporary(nook, project, id.into(), needed_by);
        }
        Ok(())
    }

    /// Removes what earlier trials of `project` left, unless one runs.
    fn remove_left_by_trial(&self, project: &ProjectName) -> Result<(), Error> {
        let nook = &self.0.nook;
        if !trial::left::is_any(nook, project) {
            return Ok(());
        }
        // A trial that starts now waits for it before it makes its directory.
        let _lock = ProjectLock::acquire(&nook.project_lock(project))?;
        let is_trying = {
            let running = self.running();
            let running = running.as_ref().ok_or_else(Error::daemon_stopping)?;
            running.trying.contains(project)
        };
        if !is_trying {
            trial::left::remove(nook, project)?;
        }
        Ok(())
    }
}
