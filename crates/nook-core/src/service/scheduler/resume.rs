//! A resume goes on in the conversation that a task had, in the same worktree, as a new run.

use nook_protocol::event::Retry;

use super::Scheduler;
use super::retry::retry_by_the_user;
use super::run_again::{Again, GoesOn, Runs, Text};
use crate::Error;
use crate::records::config::Config;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId};
use crate::records::transition::Trigger;
use crate::repository::project::ProjectName;
use crate::run::account::{Accounts, Obstacle};
use crate::run::resume::in_the_way::why_not;
use crate::run::resume::resumed_by;
use crate::run::resume::{agent_of, can_never_go_on, check, check_state, refuse};
use crate::run::retry::ensure_retryable;

impl Scheduler {
    /// Returns without waiting for the agent.
    ///
    /// The agent gets `prompt`, and what happened to the task since it stopped, with everything
    /// that the user wrote since and no agent got. The last of that is the default for `prompt`,
    /// unless the agent cannot get one: then it stays for a later run. The user talks to the agent
    /// if the task was created interactive, whatever the last conversation was.
    ///
    /// If the conversation is gone when the agent starts, the task is Failed, unless the user said
    /// `or_retry`: then the agent starts in a new conversation, with everything that the user asked
    /// for.
    ///
    /// A refusal changes nothing. That the conversation cannot be read now is no reason to give it
    /// up, so that is refused also with `or_retry`.
    pub async fn resume(
        &self,
        project: ProjectName,
        id: TaskId,
        prompt: Option<String>,
        or_retry: bool,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            this.run_again(
                &project,
                id,
                Text::of(prompt.as_deref()),
                |task, history, _, config| {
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
                    let is_lost = || can_never_go_on(history, accounts, config, talks);
                    match resumed {
                        Err(_) if or_retry && is_lost() => {
                            let prompt = prompt.as_deref();
                            retry_by_the_user(task, history, config, prompt, None, GoesOn::Anew)
                        }
                        resumed => resumed,
                    }
                },
            )
        })
        .await
    }
}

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
    let triggers = (Trigger::Resume, Trigger::ResumeAtLimit);
    Ok(retry.map(|retry| Again {
        reason: "the user resumed the task".to_owned(),
        runs: Runs::Agent(retry, triggers, goes_on),
    }))
}

/// The inner error says why the agent cannot go on in its last conversation.
///
/// Fails if nobody can say now whether it can, because of its account. The conversation is not lost
/// then.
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

/// `has_account` can say why the agent has none.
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
    let without = resumed_by(history, agent, talks);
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
