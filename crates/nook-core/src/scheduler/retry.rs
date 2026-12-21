//! A task that failed or ended in an error can be retried: its agent runs again in
//! the same worktree, as a new run of the task. A retry waits in Queued like a new
//! task. Unlike a new one, it then already has a worktree and a branch.

use tokio::task::spawn_blocking;

use super::Scheduler;
use crate::Error;
#[cfg(doc)]
use crate::branch::BranchError;
use crate::branch::base_branch;
#[cfg(doc)]
use crate::config::ConfigError;
use crate::config::{Config, load_project};
use crate::event::{Retry, StateChanged};
#[cfg(doc)]
use crate::project::ProjectError;
use crate::project::{ProjectName, Registry};
#[cfg(doc)]
use crate::retry::RetryError;
use crate::retry::{self, History};
use crate::store::EventStore;
use crate::task::{Task, TaskError, TaskId};
#[cfg(doc)]
use crate::task_git::TaskGitError;
use crate::transition::Trigger;

/// Another run of the agent of a task that has ended.
pub(super) struct Again {
    /// What starts the run, and what queues it.
    pub(super) triggers: (Trigger, Trigger),
    pub(super) reason: String,
    pub(super) retry: Retry,
}

impl Scheduler {
    /// Runs the agent of a task that has ended again, in the worktree of the task and
    /// on top of what is there, as a new run of the task. Returns the task without
    /// waiting for the agent: Preparing if a slot is free, and Queued otherwise.
    ///
    /// The agent gets `prompt` after everything that the user asked for before
    /// ([`crate::requests`]), and without it only what they wrote when they created the
    /// task. `agent` defaults to the agent of the last run. Both `nook.toml` files are
    /// read again when the run starts. The worktree is not prepared again, and keeps the
    /// settings that it was prepared with, unless no run has finished preparing it.
    /// A dropped task gets a new worktree from its branch.
    /// If the task was created interactive, the user talks to the agent again, and
    /// there may be no prompt. Otherwise the agent works alone, also after a
    /// conversation.
    ///
    /// A refusal changes nothing.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonStopping`] once the scheduler is closed,
    /// [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no such
    /// project or task, [`RetryError::NotRetryable`] if the task is not Failed, Error,
    /// or Dropped, [`TaskError::PromptEmpty`] if `prompt` is blank and the task is not
    /// interactive, [`TaskError::PromptMissing`] if there is no prompt to use,
    /// [`ConfigError::NoInteractiveArgs`] or [`ConfigError::PromptNotPassed`] if the task is
    /// interactive and the agent cannot run so, [`TaskGitError::WorktreeGone`]
    /// if its worktree was removed or is not one of the repository,
    /// [`TaskGitError::NotOnTaskBranch`] if the worktree is on another branch,
    /// [`BranchError::BranchNotFound`] or [`RetryError::DroppedBranchGone`] if the branch is
    /// gone, and the errors of [`config::load`](crate::config::load),
    /// [`Config::agent`](crate::config::Config::agent) and of the event store.
    ///
    /// # Panics
    ///
    /// Panics if retrying the task panics.
    pub async fn retry(
        &self,
        project: ProjectName,
        id: TaskId,
        prompt: Option<String>,
        agent: Option<String>,
    ) -> Result<Task, Error> {
        let this = self.clone();
        spawn_blocking(move || this.retry_now(&project, id, prompt.as_deref(), agent.as_deref()))
            .await
            .expect("retrying a task does not panic")
    }

    fn retry_now(
        &self,
        project: &ProjectName,
        id: TaskId,
        prompt: Option<&str>,
        agent: Option<&str>,
    ) -> Result<Task, Error> {
        self.run_again(project, id, |store, history, config| {
            retry::ensure_retryable(&store.task(id)?)?;
            let is_blank = prompt.is_some_and(|prompt| prompt.trim().is_empty());
            if is_blank && !history.created_interactive {
                return Err(TaskError::PromptEmpty.into());
            }
            let prompt = prompt.or(history.requests.first()).map(str::to_owned);
            let agent = config.agent(agent.or(history.agent.as_deref()))?;
            if history.created_interactive {
                agent.check_interactive(prompt.is_some())?;
            } else if prompt.is_none() {
                return Err(TaskError::PromptMissing { id }.into());
            }
            Ok(Again {
                triggers: (Trigger::Retry, Trigger::RetryAtLimit),
                reason: "the user asked for a retry".to_owned(),
                retry: Retry {
                    prompt,
                    agent: agent.name.clone(),
                    interactive: Some(history.created_interactive),
                    fix: Vec::new(),
                },
            })
        })
    }

    /// Starts or queues another run of the agent of a task that has ended, as `ask` says,
    /// unless it refuses. `ask` is called again if it had to wait for the earlier run.
    pub(super) fn run_again(
        &self,
        project: &ProjectName,
        id: TaskId,
        ask: impl Fn(&EventStore, &History, &Config) -> Result<Again, Error>,
    ) -> Result<Task, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let limit = loaded.config.max_parallel;
        let mut store = self.open_store(project)?;
        // The lock is held to the end. It is taken before `running`, and never the
        // other way round.
        let (_lock, (task, history, again)) = self.lock_when_over(project, id, || {
            let task = store.task(id)?;
            let history = History::read(&store.events(id)?);
            let again = ask(&store, &history, &loaded.config)?;
            Ok((task, history, again))
        })?;
        // Found again when the run starts.
        let repo = &registered.git_dir;
        let index = self.0.nook.task_index(project, id);
        let base = base_branch(repo, &loaded.config)?;
        history.find_worktree(repo, &task, index, &base)?;

        let mut running = self.running();
        let running = running.as_mut().ok_or(Error::DaemonStopping)?;
        // The project may have been removed while the configuration was read.
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let task = store.request_retry(id, limit, |may_start| {
            let (trigger, reason) = if may_start {
                (again.triggers.0, again.reason)
            } else {
                let reason = format!("{}, which waits for one of {limit} slots", again.reason);
                (again.triggers.1, reason)
            };
            let change = StateChanged::new(task.state, trigger, reason)?;
            Ok(change.with_retry(again.retry))
        })?;
        Ok(self.start_requested(running, &mut store, project, limit, task))
    }
}

#[cfg(test)]
mod tests {
    use crate::project::ProjectName;
    use crate::scheduler::Scheduler;
    use crate::scheduler::tests::run_again_while_the_earlier_run_ends;
    use crate::task::TaskState;

    #[tokio::test]
    async fn a_retry_waits_for_a_run_that_has_yet_to_compare_the_refs() {
        let ask = |scheduler: &Scheduler, project: &ProjectName, id| {
            scheduler.retry_now(project, id, None, None)
        };
        run_again_while_the_earlier_run_ends(TaskState::Running, TaskState::Preparing, ask).await;
    }
}
