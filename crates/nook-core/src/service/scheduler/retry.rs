//! A retry runs the agent of a task that has ended again, in the same worktree, as a new run.

use nook_protocol::event::Retry;

use super::Scheduler;
use super::run_again::{Again, GoesOn, Runs, Text};
use crate::Error;
use crate::records::config::{Agent, Config};
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId};
use crate::records::transition::Trigger;
use crate::repository::project::ProjectName;
use crate::run::retry::ensure_retryable;

impl Scheduler {
    /// Returns without waiting for the agent.
    ///
    /// The agent gets `prompt` after everything that the user asked for before
    /// ([`nook_protocol::requests`]), and without it only what they wrote when they created the
    /// task. What they wrote for an earlier run that no agent got is the default for `prompt`. With
    /// the first prompt again, it stays for a later run. An agent that cannot get a prompt when the
    /// user talks to it gets no default.
    ///
    /// `agent` defaults to the agent of the last run. The worktree keeps the settings that it was
    /// prepared with, unless no run has finished preparing it. A dropped task gets a new worktree
    /// from its branch. If the task was created interactive, the user talks to the agent again.
    /// Otherwise it works alone, also after a conversation.
    ///
    /// A refusal changes nothing.
    pub async fn retry(
        &self,
        project: ProjectName,
        id: TaskId,
        prompt: Option<String>,
        agent: Option<String>,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            let (prompt, agent) = (prompt.as_deref(), agent.as_deref());
            this.run_again(
                &project,
                id,
                Text::of(prompt),
                |task, history, _, config| {
                    retry_by_the_user(task, history, config, prompt, agent, GoesOn::No)
                },
            )
        })
        .await
    }
}

/// `starts` says whether the user retries it because the conversation is gone.
pub(super) fn retry_by_the_user(
    task: &Task,
    history: &History,
    config: &Config,
    prompt: Option<&str>,
    agent: Option<&str>,
    starts: GoesOn,
) -> Result<Again, Error> {
    ensure_retryable(task)?;
    let agent = config.agent(agent.or(history.agent()))?;
    let retry = start_over(task.id, history, agent, prompt, starts == GoesOn::Anew)?;
    Ok(Again {
        reason: "the user asked for a retry".to_owned(),
        runs: Runs::Agent(retry, (Trigger::Retry, Trigger::RetryAtLimit), starts),
    })
}

/// The default for `prompt` is what the user asked for last if the agent is told everything, as
/// `tells_all` says.
fn start_over(
    id: TaskId,
    history: &History,
    agent: &Agent,
    prompt: Option<&str>,
    tells_all: bool,
) -> Result<Retry, Error> {
    let talks = history.was_created_to_talk();
    let is_blank = prompt.is_some_and(|prompt| prompt.trim().is_empty());
    if is_blank && !talks {
        return Err(Error::other("the prompt is empty"));
    }
    prompt.map_or(Ok(()), |new| history.ensure_fits(new))?;
    let first = history.first_prompt();
    // With the first prompt alone, the agent would not get the others.
    let mut left = history.undelivered.prompts().iter().rev();
    let left = left.find(|left| Some(left.as_str()) != first);
    let left = left.map(String::as_str);
    let last = history.last_asked().filter(|_| tells_all);
    let default = last.or(left).or(first);
    let prompt = prompt.or(default.filter(|_| agent.takes_prompt(talks)));
    if talks {
        agent.check_interactive(prompt.is_some())?;
    } else if prompt.is_none() {
        return Err(Error::other(format!("task {id} has no recorded prompt")));
    }
    Ok(Retry {
        prompt: prompt.map(str::to_owned),
        agent: agent.name.clone(),
        interactive: talks,
        fix: Vec::new(),
    })
}

#[cfg(test)]
mod tests;
