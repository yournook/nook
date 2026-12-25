//! A task that has stopped can be resumed: its agent goes on in the conversation that it had,
//! in the same worktree, as a new run of the task. It waits in Queued like a retry.

use super::Scheduler;
use super::run_again::{Again, Runs};
use crate::Error;
use crate::config::Config;
use crate::event::Retry;
use crate::project::ProjectName;
use crate::resume::{check, check_state, refuse};
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::transition::Trigger;

impl Scheduler {
    /// Lets the agent of a task that has stopped go on in its last conversation, as a new run
    /// of the task. Returns the task without waiting for the agent: Preparing if a slot is
    /// free, and Queued otherwise.
    ///
    /// The agent gets `prompt`, and what happened to the task since it stopped. It is told to go
    /// on if there is no prompt. A later retry gets the prompt too, after what the user asked for
    /// before. The user talks to the agent if the task was created interactive, whatever the last
    /// conversation was.
    ///
    /// If the conversation is gone when the agent starts, the task is Failed, and the user is
    /// asked whether to retry it. Otherwise it is as for [`Scheduler::retry`].
    ///
    /// A refusal changes nothing.
    ///
    /// # Errors
    ///
    /// Fails if the task has not stopped or is closed, if its agent cannot go on in its last
    /// conversation, and as [`Scheduler::retry`] does.
    pub async fn resume(
        &self,
        project: ProjectName,
        id: TaskId,
        prompt: Option<String>,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            this.run_again(&project, id, |task, history, _, config| {
                check_state(task.state).map_err(|why| refuse(task, &why))?;
                let retry = go_on(task, history, config, prompt.clone())?;
                Ok(Again {
                    reason: "the user resumed the task".to_owned(),
                    runs: Runs::Agent(retry, (Trigger::Resume, Trigger::ResumeAtLimit)),
                })
            })
        })
        .await
    }
}

/// The run in which the agent of `task` goes on in its last conversation, with `prompt`.
fn go_on(
    task: &Task,
    history: &History,
    config: &Config,
    prompt: Option<String>,
) -> Result<Retry, Error> {
    let talks = history.was_created_to_talk();
    let is_blank = { prompt.as_deref() }.is_some_and(|prompt| prompt.trim().is_empty());
    if is_blank && !talks {
        return Err(Error::other("the prompt is empty"));
    }
    let conversation = history.conversation();
    let name = conversation.map(|it| it.agent.as_str());
    let agent = config.agent(name.or(history.agent()))?;
    check(conversation, agent, talks).map_err(|why| refuse(task, &why))?;
    if talks {
        agent.check_interactive(prompt.is_some())?;
    }
    Ok(Retry {
        prompt,
        agent: agent.name.clone(),
        interactive: talks,
        fix: Vec::new(),
    })
}
