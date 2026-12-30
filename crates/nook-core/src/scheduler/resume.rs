//! A task that has stopped can be resumed: its agent goes on in the conversation that it had,
//! in the same worktree, as a new run of the task. It waits in Queued like a retry.

use super::Scheduler;
use super::retry::retry_by_the_user;
use super::retry_stop::Asked;
use super::run_again::{Again, GoesOn};
use crate::Error;
use crate::account::{Accounts, Obstacle};
use crate::config::Config;
use crate::event::Retry;
use crate::project::ProjectName;
use crate::resume::in_the_way::why_not;
use crate::resume::{IfResumed, agent_of, can_never_go_on, check};
use crate::retry_stop::resume::BEGINS_ANEW;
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
            this.run_again(&project, id, |task, history, store, config| {
                let asked = Asked::of(store, task, history)?;
                let or_retry = or_retry && asked.ensure_retryable().is_ok();
                let goes_on = if or_retry {
                    GoesOn::OrAnew
                } else {
                    GoesOn::Yes
                };
                // A held retry repeats nothing that was asked before, see `go_on_with`.
                let repeated = history.last_asked().filter(|_| !asked.is_held);
                let told = prompt.as_deref().or(repeated);
                if or_retry && let Some(new) = told {
                    history.ensure_all_fits(new)?;
                }
                let accounts = &this.0.accounts;
                let resumed = by_the_user(asked, accounts, config, prompt.clone(), goes_on)?;
                let is_lost = || {
                    asked.begins_anew() || can_never_go_on(history, accounts, config, asked.talks())
                };
                match resumed {
                    Err(_) if or_retry && is_lost() => {
                        retry_by_the_user(asked, config, prompt.as_deref(), None, GoesOn::Anew)
                    }
                    resumed => resumed,
                }
            })
        })
        .await
    }
}

/// The run that the user asks for if they resume the task that is `asked` about with `prompt`. The
/// two errors are those of [`go_on`].
fn by_the_user(
    asked: Asked<'_>,
    accounts: &Accounts,
    config: &Config,
    prompt: Option<String>,
    goes_on: GoesOn,
) -> Result<Result<Again, Error>, Error> {
    asked.ensure_resumable()?;
    if asked.begins_anew() {
        return Ok(Err(asked.refuse(BEGINS_ANEW)));
    }
    let retry = go_on(asked, accounts, config, prompt, asked.talks())?;
    let triggers = (Trigger::Resume, Trigger::ResumeAtLimit);
    Ok(retry.map(|retry| Again {
        reason: "the user resumed the task".to_owned(),
        runs: asked.runs(retry, triggers, goes_on),
        rule: None,
        by_lead: None,
    }))
}

/// The run in which the agent of the task that is `asked` about goes on in its last conversation,
/// with `prompt`. `talks` says whether the user talks to it. The inner error says why the agent
/// cannot go on in it.
///
/// # Errors
///
/// Fails if nobody can say now whether it can, because of its account. The conversation is not
/// lost then.
pub(super) fn go_on(
    asked: Asked<'_>,
    accounts: &Accounts,
    config: &Config,
    prompt: Option<String>,
    talks: bool,
) -> Result<Result<Retry, Error>, Error> {
    // First, because the record is in the home of the account.
    let has_account = match accounts.check(asked.history.conversation(), &config.env) {
        Err(Obstacle::Now(why)) => return Err(asked.refuse(&why)),
        checked => checked,
    };
    Ok(go_on_with(asked, has_account, config, prompt, talks))
}

/// Like [`go_on`], once it is known whether the agent `has_account`, or why not.
fn go_on_with(
    asked: Asked<'_>,
    has_account: Result<(), Obstacle>,
    config: &Config,
    prompt: Option<String>,
    talks: bool,
) -> Result<Retry, Error> {
    let is_blank = { prompt.as_deref() }.is_some_and(|prompt| prompt.trim().is_empty());
    if is_blank && !talks {
        return Err(Error::other("the prompt is empty"));
    }
    let history = asked.history;
    let conversation = history.conversation();
    let agent = agent_of(history, config)?;
    has_account
        .map_err(|obstacle| why_not(obstacle, conversation, agent, talks))
        .and_then(|()| check(conversation, agent, talks))
        .map_err(|why| asked.refuse(&why))?;
    // A later run can need a new conversation, whose agent gets all of it.
    { prompt.as_deref() }.map_or(Ok(()), |new| asked.ensure_fits(new))?;
    let without = IfResumed::of(history, agent, talks);
    let prompt = if asked.is_held {
        // The agent gets what the user wrote before with the rest.
        history.ensure_told_alone(agent)?;
        prompt
    } else {
        prompt.or(without.prompt)
    };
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
