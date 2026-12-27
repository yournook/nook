//! What a person is told about a resume of a task whose automatic retry the stop holds in the
//! queue. `scheduler/resume.rs` decides about the resume itself, as about any other.
//!
//! The run waits already, and Nook decided whether its agent goes on in its conversation when it
//! queued that. The person takes over that run. So a resume is refused if the run begins a new
//! conversation, and as any other if the agent cannot go on now.

use crate::account::Accounts;
use crate::config::Config;
use crate::error::describe;
use crate::resume::{IfResumed, agent_of, if_it_goes_on};
use crate::status::TaskDetails;
use crate::task::TaskId;
use crate::task::history::History;

/// Why a task cannot be resumed whose held retry is not to go on in the last conversation.
pub(crate) const BEGINS_ANEW: &str = "the retry that waits begins a new conversation";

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
    if history.goes_on_in().is_none() {
        return Err(BEGINS_ANEW.to_owned());
    }
    let does = if_it_goes_on(history, accounts, config, false)?;
    { agent_of(history, config).and_then(|agent| history.ensure_told_alone(agent)) }
        .map_err(|error| describe(&error))?;
    Ok(does)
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
