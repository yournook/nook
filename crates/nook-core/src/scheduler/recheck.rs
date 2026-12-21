//! A task that has ended can be rechecked: its checks run again in a slot, as a
//! new run of the task. A recheck never waits in Queued. Queued leads to
//! Preparing, which creates a worktree, and what was verified could change
//! while it waited.

use tokio::task::spawn_blocking;

use super::Scheduler;
use crate::Error;
#[cfg(doc)]
use crate::branch::BranchError;
use crate::branch::ensure_at;
use crate::config::load_project;
use crate::event::StateChanged;
use crate::limit::GateLimit;
use crate::prepared;
#[cfg(doc)]
use crate::project::ProjectError;
use crate::project::{ProjectName, Registry};
#[cfg(doc)]
use crate::recheck::RecheckError;
use crate::recheck::{self, Recheck};
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::{Task, TaskId};
use crate::task_git::{TaskGit, TaskGitError};
use crate::transition::Trigger;
use crate::worktree::has_worktree;

impl Scheduler {
    /// Runs the checks of a task that has ended again, on the commit that was
    /// checked and without the agent, as a new run of the task, and returns the
    /// task, which is then Verifying, without waiting for the checks.
    ///
    /// Both `nook.toml` files are read again, except for the settings that the
    /// worktree was prepared with. A check whose result differs from an earlier
    /// run on the same commit, with the same command and environment, makes the
    /// task Needs review when it ends.
    ///
    /// If `more_time` is not empty, the gates that it names, which did not finish in
    /// the last run, get the new limits, for this task only. Only the checks without a
    /// result in the last run run again then, and the others keep theirs.
    ///
    /// A refusal changes nothing, and the checks are, in this order: the task
    /// is not Needs review, Failed, or Error; a person rejected it; `more_time` names a
    /// gate that finished, or gives a limit that a `nook.toml` cannot have; it has no
    /// recorded commit; its branch is gone or points elsewhere; its worktree is
    /// gone or not one of the repository; its worktree differs from the
    /// commit; and no slot is free. A queued task would take a slot first.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonStopping`] once the scheduler is closed,
    /// [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no
    /// such project or task, [`RecheckError::NotRecheckable`], [`RecheckError::RejectedTask`],
    /// [`RecheckError::NoMoreTime`], [`TaskError::CommitMissing`], [`BranchError::BranchNotFound`],
    /// [`BranchError::BranchMoved`], [`TaskGitError::WorktreeGone`],
    /// [`TaskGitError::WorktreeChanged`], [`RecheckError::NoFreeSlot`], the errors of
    /// [`config::load`](crate::config::load) and of the event store.
    ///
    /// # Panics
    ///
    /// Panics if rechecking the task panics.
    pub async fn recheck(
        &self,
        project: ProjectName,
        id: TaskId,
        more_time: Vec<GateLimit>,
    ) -> Result<Task, Error> {
        let this = self.clone();
        spawn_blocking(move || this.recheck_now(&project, id, more_time))
            .await
            .expect("rechecking a task does not panic")
    }

    fn recheck_now(
        &self,
        project: &ProjectName,
        id: TaskId,
        more_time: Vec<GateLimit>,
    ) -> Result<Task, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let limit = loaded.config.max_parallel;
        let mut store = self.open_store(project)?;
        // The lock is held to the end. It is taken before `running`, and never the
        // other way round.
        let (_lock, (task, recheck)) = self.lock_when_over(project, id, || {
            let task = store.task(id)?;
            let events = store.events(id)?;
            recheck::ensure_recheckable(&task, &events)?;
            recheck::ensure_more_time_fits(&task, &events, &more_time)?;
            let recheck = Recheck::read(&task, &events)?;
            Ok((task, recheck))
        })?;

        let repo = &registered.git_dir;
        ensure_at(repo, id, &task.branch, &recheck.commit, "rechecked")?;
        if !has_worktree(repo, &task)? || !task.worktree.exists() {
            return Err(TaskGitError::WorktreeGone {
                id,
                path: task.worktree,
            }
            .into());
        }
        // What the agent may have changed in the worktree is compared here, and
        // again when the run starts.
        let worktree = recheck
            .worktree
            .unwrap_or_else(|| loaded.config.worktree.clone());
        let prepared: Vec<_> = prepared::paths(&worktree).collect();
        let index = self.0.nook.task_index(project, id);
        TaskGit::reopen(id, repo, &task.worktree, index)?
            .ensure_matches(&recheck.commit, &prepared)?;

        let mut running = self.running();
        let running = running.as_mut().ok_or(Error::DaemonStopping)?;
        // The project may have been removed while the configuration was read.
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        // Queued tasks have waited longer, so they take free slots first.
        self.fill(running, &mut store, project, limit)?;
        let reason = if more_time.is_empty() {
            "the user asked for a recheck".to_owned()
        } else {
            let gates = more_time.iter().map(|gate| {
                let limit = crate::limit::show(gate.timeout);
                format!("{:?} {limit}", gate.name)
            });
            let gates: Vec<String> = gates.collect();
            format!("the user gave more time: {}", gates.join(", "))
        };
        let change =
            StateChanged::new(task.state, Trigger::Recheck, reason)?.with_more_time(more_time);
        let task = store.change_state_in_slot(id, change, limit)?;
        running.start(self, project, task.clone());
        Ok(task)
    }
}

#[cfg(test)]
mod tests {
    use crate::project::ProjectName;
    use crate::scheduler::Scheduler;
    use crate::scheduler::tests::run_again_while_the_earlier_run_ends;
    use crate::task::TaskState;

    #[tokio::test]
    async fn a_recheck_waits_for_a_run_that_has_yet_to_compare_the_refs() {
        let ask = |scheduler: &Scheduler, project: &ProjectName, id| {
            scheduler.recheck_now(project, id, Vec::new())
        };
        run_again_while_the_earlier_run_ends(TaskState::Verifying, TaskState::Verifying, ask).await;
    }
}
