//! A resume by a person of a task whose automatic retry the stop holds in the queue.
//!
//! The run waits already, and Nook decided whether its agent goes on in its conversation when it
//! queued that. The person takes over that run. So a resume is refused if the run begins a new
//! conversation, and as any other if the agent cannot go on now.

use crate::Error;
use crate::account::Accounts;
use crate::config::Config;
use crate::event::TakenConversation;
use crate::resume::{IfResumed, can_never_go_on, if_it_goes_on};
use crate::status::TaskDetails;
use crate::task::TaskId;
use crate::task::history::History;

/// What a resume does now of the task with `history`, whose retry is held. Nobody talks to its
/// agent, because Nook had planned that it works alone.
///
/// # Errors
///
/// Fails, with the reason, if it cannot be resumed.
pub(crate) fn if_resumed(
    history: &History,
    accounts: &Accounts,
    config: &Config,
) -> Result<IfResumed, String> {
    let does = if_it_goes_on(history, accounts, config, false)?;
    if history.goes_on_in().is_none() {
        return Err("the retry that waits begins a new conversation".to_owned());
    }
    Ok(does)
}

/// What becomes of the conversation of the task `id` with `history`, whose held retry a person
/// takes over with a resume. With `or_retry`, they want a new one if its agent cannot go on.
///
/// # Errors
///
/// Fails if the agent cannot go on, and, with `or_retry`, only if nobody can say now whether it can.
pub(crate) fn conversation(
    id: TaskId,
    history: &History,
    accounts: &Accounts,
    config: &Config,
    or_retry: bool,
) -> Result<Option<TakenConversation>, Error> {
    let Err(why) = if_resumed(history, accounts, config) else {
        return Ok((!or_retry).then_some(TakenConversation::OrAsk));
    };
    if or_retry && history.goes_on_in().is_none() {
        // As Nook had planned.
        return Ok(None);
    }
    if or_retry && can_never_go_on(history, accounts, config, false) {
        return Ok(Some(TakenConversation::Gone));
    }
    Err(Error::other(refusal(id, &why)))
}

/// What a person is told who wanted to resume the task `id`, whose retry is held, with `why` that
/// is not possible.
pub(crate) fn refusal(id: TaskId, why: &str) -> String {
    format!(
        "task {id} cannot be resumed: {why}; `nook task retry {id}` lets the retry that waits \
         start, in a new conversation if the last one is gone"
    )
}

impl TaskDetails {
    /// Whether the task waits in the queue for an automatic retry that the stop holds back, so that
    /// a person can take that over.
    pub(crate) fn has_held_retry(&self) -> bool {
        self.task.state.is_pending() && self.task.starts.retry_stop.is_some()
    }
}

#[cfg(test)]
mod tests;
