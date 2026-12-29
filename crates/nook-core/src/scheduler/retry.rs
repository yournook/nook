//! A task that failed or ended in an error can be retried: its agent runs again in
//! the same worktree, as a new run of the task. A retry waits in Queued like a new
//! task. Unlike a new one, it then already has a worktree and a branch.

use super::Scheduler;
use super::retry_stop::Asked;
use super::run_again::{Again, GoesOn};
use crate::Error;
use crate::config::{Agent, Config};
use crate::event::Retry;
use crate::project::ProjectName;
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
    /// conversation was gone, is the default for `prompt`. With the first prompt again, it
    /// stays for a later run. An agent that cannot get a prompt when the user talks to it gets
    /// no default, and the user says it on the terminal. `agent` defaults to the agent
    /// of the last run. Both `nook.toml` files are read again when the run starts. The
    /// worktree is not prepared again, and keeps the settings that it was prepared with,
    /// unless no run has finished preparing it.
    /// A dropped task gets a new worktree from its branch. One that waits in the queue for an
    /// automatic retry while those are [stopped](crate::retry_stop) goes on with that run, which
    /// is the user's then: it works alone, stays in its conversation if it can and has no other
    /// `agent`, and gets `prompt` too.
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
            let (prompt, agent) = (prompt.as_deref(), agent.as_deref());
            this.run_again(&project, id, |task, history, store, config| {
                let asked = Asked::of(store, task, history)?;
                retry_by_the_user(asked, config, prompt, agent, GoesOn::No)
            })
        })
        .await
    }
}

/// The run that the user asks for if they retry the task that is `asked` about with `prompt` and
/// `agent`. `starts` says whether that is because the conversation is gone.
pub(super) fn retry_by_the_user(
    asked: Asked<'_>,
    config: &Config,
    prompt: Option<&str>,
    agent: Option<&str>,
    starts: GoesOn,
) -> Result<Again, Error> {
    asked.ensure_retryable()?;
    let agent = config.agent(agent.or(asked.history.agent()))?;
    let retry = start_over(asked, agent, prompt, starts == GoesOn::Anew)?;
    Ok(Again {
        reason: "the user asked for a retry".to_owned(),
        runs: asked.runs(retry, (Trigger::Retry, Trigger::RetryAtLimit), starts),
        rule: None,
        by_lead: None,
    })
}

/// The run in which `agent` works on the task that is `asked` about in a new conversation, with
/// `prompt`. The default for that is what the user asked for last if the agent is told everything,
/// as `tells_all` says. In a held retry, Nook tells the agent everything itself, so there is none.
fn start_over(
    asked: Asked<'_>,
    agent: &Agent,
    prompt: Option<&str>,
    tells_all: bool,
) -> Result<Retry, Error> {
    let (history, talks) = (asked.history, asked.talks());
    let is_blank = prompt.is_some_and(|prompt| prompt.trim().is_empty());
    if is_blank && !talks {
        return Err(Error::other("the prompt is empty"));
    }
    prompt.map_or(Ok(()), |new| asked.ensure_fits(new))?;
    let prompt = if asked.is_held {
        history.ensure_told_alone(agent)?;
        prompt
    } else {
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
            let id = asked.task.id;
            return Err(Error::other(format!("task {id} has no recorded prompt")));
        }
        prompt
    };
    Ok(Retry {
        prompt: prompt.map(str::to_owned),
        agent: agent.name.clone(),
        interactive: talks,
        fix: Vec::new(),
    })
}

#[cfg(test)]
mod tests;
