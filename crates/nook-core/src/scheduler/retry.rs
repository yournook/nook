//! A task that failed or ended in an error can be retried: its agent runs again in
//! the same worktree, as a new run of the task. A retry waits in Queued like a new
//! task. Unlike a new one, it then already has a worktree and a branch.

use super::Scheduler;
use super::run_again::{Again, Runs};
use crate::Error;
use crate::event::Retry;
use crate::project::ProjectName;
use crate::retry;
use crate::task::{Task, TaskId};
use crate::transition::Trigger;

impl Scheduler {
    /// Runs the agent of a task that has ended again, in the worktree of the task and
    /// on top of what is there, as a new run of the task. Returns the task without
    /// waiting for the agent: Preparing if a slot is free, and Queued otherwise.
    ///
    /// The agent gets `prompt` after everything that the user asked for before
    /// ([`crate::requests`]), and without it only what they wrote when they created the
    /// task. What they wrote for an earlier run that no agent got, for example because the
    /// conversation was gone, is the default for `prompt`. `agent` defaults to the agent
    /// of the last run. Both `nook.toml` files are read again when the run starts. The
    /// worktree is not prepared again, and keeps the settings that it was prepared with,
    /// unless no run has finished preparing it.
    /// A dropped task gets a new worktree from its branch.
    /// If the task was created interactive, the user talks to the agent again, and
    /// there may be no prompt. Otherwise the agent works alone, also after a
    /// conversation.
    ///
    /// A refusal changes nothing.
    ///
    /// # Errors
    ///
    /// Fails once the scheduler is closed, if there is no such project or task, if the
    /// task is not Failed, Error, or Dropped, if `prompt` is blank and the task is not
    /// interactive, if there is no prompt to use, if the task is interactive and the
    /// agent cannot run so, if its worktree was removed, is not one of the repository, or
    /// is on another branch, if the branch is gone, and as
    /// [`config::load`](crate::config::load),
    /// [`Config::agent`](crate::config::Config::agent), and the event store do.
    pub async fn retry(
        &self,
        project: ProjectName,
        id: TaskId,
        prompt: Option<String>,
        agent: Option<String>,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            this.run_again(&project, id, |task, history, _, config| {
                retry::ensure_retryable(task)?;
                let prompt = prompt.as_deref();
                let is_blank = prompt.is_some_and(|prompt| prompt.trim().is_empty());
                if is_blank && !history.was_created_to_talk() {
                    return Err(Error::other("the prompt is empty"));
                }
                let first = history.first_prompt();
                // With the first prompt alone, the agent would not get the others.
                let mut left = history.undelivered.prompts().iter().rev();
                let left = left.find(|left| Some(left.as_str()) != first);
                let prompt = prompt.or(left.map(String::as_str)).or(first);
                let prompt = prompt.map(str::to_owned);
                let agent = config.agent(agent.as_deref().or(history.agent()))?;
                if history.was_created_to_talk() {
                    agent.check_interactive(prompt.is_some())?;
                } else if prompt.is_none() {
                    return Err(Error::other(format!("task {id} has no recorded prompt")));
                }
                let retry = Retry {
                    prompt,
                    agent: agent.name.clone(),
                    interactive: history.was_created_to_talk(),
                    fix: Vec::new(),
                };
                Ok(Again {
                    reason: "the user asked for a retry".to_owned(),
                    runs: Runs::Agent(retry, (Trigger::Retry, Trigger::RetryAtLimit)),
                })
            })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use tokio::runtime::Handle;

    use crate::project::ProjectName;
    use crate::scheduler::Scheduler;
    use crate::scheduler::tests::run_again_while_the_earlier_run_ends;
    use crate::task::TaskState;

    #[tokio::test]
    async fn a_retry_waits_for_a_run_that_has_yet_to_compare_the_refs() {
        let ask = |scheduler: &Scheduler, project: &ProjectName, id| {
            Handle::current().block_on(scheduler.retry(project.clone(), id, None, None))
        };
        run_again_while_the_earlier_run_ends(TaskState::Running, TaskState::Preparing, ask).await;
    }
}
