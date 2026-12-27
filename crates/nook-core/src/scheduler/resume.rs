//! A task that has stopped can be resumed: its agent goes on in the conversation that it had,
//! in the same worktree, as a new run of the task. It waits in Queued like a retry.

use super::Scheduler;
use super::retry::retry_by_the_user;
use super::retry_stop::Asks;
use super::run_again::{Again, GoesOn, Runs};
use crate::Error;
use crate::account::{Accounts, Obstacle};
use crate::config::Config;
use crate::event::Retry;
use crate::project::ProjectName;
use crate::resume::in_the_way::why_not;
use crate::resume::{IfResumed, agent_of, can_never_go_on, check, check_state, refuse};
use crate::retry::ensure_retryable;
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::transition::Trigger;

impl Scheduler {
    /// Lets the agent of a task that has stopped go on in its last conversation, as a new run
    /// of the task. Returns the task without waiting for the agent: Preparing if a slot is
    /// free, and Queued otherwise.
    ///
    /// The agent gets `prompt`, and what happened to the task since it stopped, with everything
    /// that the user wrote since and no agent got. The last of that is the default for `prompt`,
    /// unless the agent cannot get one: then it stays for a later run. Without either, the agent
    /// is told to go on. A later retry gets the prompt too, after what the user asked for before.
    /// The user talks to the agent if the task was created interactive, whatever the last
    /// conversation was.
    ///
    /// If the conversation is gone when the agent starts, the task is Failed, and the user is
    /// asked whether to retry it, unless they said so with `or_retry`: then the agent starts in a
    /// new conversation. Otherwise it is as for [`Scheduler::retry`]. With `or_retry`, a new
    /// conversation begins with everything that the user asked for, also without a `prompt`.
    ///
    /// A task that waits in the queue for an automatic retry while those are
    /// [stopped](crate::retry_stop) goes on with that run, which is the user's then. It works alone.
    /// If Nook had planned a new conversation for it, it cannot be resumed.
    ///
    /// A refusal changes nothing.
    ///
    /// # Errors
    ///
    /// Fails if the task has not stopped or is closed, if its agent cannot go on in its last
    /// conversation, and as [`Scheduler::retry`] does. With `or_retry`, a task whose agent cannot
    /// go on is retried instead, if it is one that can be retried. That the conversation cannot be
    /// read now is no reason to give it up, so that is refused.
    pub async fn resume(
        &self,
        project: ProjectName,
        id: TaskId,
        prompt: Option<String>,
        or_retry: bool,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            let asks = Asks::Resume { or_retry };
            if let Some(taken) = this.take_over_retry(&project, id, prompt.as_deref(), asks)? {
                return Ok(taken);
            }
            this.run_again(&project, id, |task, history, _, config| {
                let or_retry = or_retry && ensure_retryable(task).is_ok();
                let goes_on = if or_retry {
                    GoesOn::OrAnew
                } else {
                    GoesOn::Yes
                };
                let told = prompt.as_deref().or(history.last_asked());
                if or_retry && let Some(new) = told {
                    history.ensure_all_fits(new)?;
                }
                let accounts = &this.0.accounts;
                let resumed =
                    by_the_user(task, history, accounts, config, prompt.clone(), goes_on)?;
                let talks = history.was_created_to_talk();
                match resumed {
                    Err(_) if or_retry && can_never_go_on(history, accounts, config, talks) => {
                        let prompt = prompt.as_deref();
                        retry_by_the_user(task, history, config, prompt, None, GoesOn::Anew)
                    }
                    resumed => resumed,
                }
            })
        })
        .await
    }
}

/// The run that the user asks for if they resume `task` with `prompt`. The two errors are those of
/// [`go_on`].
fn by_the_user(
    task: &Task,
    history: &History,
    accounts: &Accounts,
    config: &Config,
    prompt: Option<String>,
    goes_on: GoesOn,
) -> Result<Result<Again, Error>, Error> {
    check_state(task.state).map_err(|why| refuse(task, &why))?;
    let talks = history.was_created_to_talk();
    let retry = go_on(task, history, accounts, config, prompt, talks)?;
    Ok(retry.map(|retry| Again {
        reason: "the user resumed the task".to_owned(),
        runs: Runs::Agent(retry, (Trigger::Resume, Trigger::ResumeAtLimit), goes_on),
    }))
}

/// The run in which the agent of `task` goes on in its last conversation, with `prompt`. `talks`
/// says whether the user talks to it. The inner error says why the agent cannot go on in it.
///
/// # Errors
///
/// Fails if nobody can say now whether it can, because of its account. The conversation is not
/// lost then.
pub(super) fn go_on(
    task: &Task,
    history: &History,
    accounts: &Accounts,
    config: &Config,
    prompt: Option<String>,
    talks: bool,
) -> Result<Result<Retry, Error>, Error> {
    // First, because the record is in the home of the account.
    let has_account = match accounts.check(history.conversation(), &config.env) {
        Err(Obstacle::Now(why)) => return Err(refuse(task, &why)),
        checked => checked,
    };
    Ok(go_on_with(
        task,
        history,
        has_account,
        config,
        prompt,
        talks,
    ))
}

/// Like [`go_on`], once it is known whether the agent `has_account`, or why not.
fn go_on_with(
    task: &Task,
    history: &History,
    has_account: Result<(), Obstacle>,
    config: &Config,
    prompt: Option<String>,
    talks: bool,
) -> Result<Retry, Error> {
    let is_blank = { prompt.as_deref() }.is_some_and(|prompt| prompt.trim().is_empty());
    if is_blank && !talks {
        return Err(Error::other("the prompt is empty"));
    }
    let conversation = history.conversation();
    let agent = agent_of(history, config)?;
    has_account
        .map_err(|obstacle| why_not(obstacle, conversation, agent, talks))
        .and_then(|()| check(conversation, agent, talks))
        .map_err(|why| refuse(task, &why))?;
    // A later run can need a new conversation, whose agent gets all of it.
    { prompt.as_deref() }.map_or(Ok(()), |new| history.ensure_fits(new))?;
    let without = IfResumed::of(history, agent, talks);
    let prompt = prompt.or(without.prompt);
    if talks {
        agent.check_interactive(prompt.is_some())?;
    }
    Ok(Retry {
        prompt,
        agent: without.agent,
        interactive: without.talks,
        fix: Vec::new(),
    })
}

#[cfg(test)]
mod tests;
