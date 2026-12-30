//! What is recorded about a retry, and when Nook retries by itself.

pub mod auto;
pub(crate) mod event;
pub mod rule;

use crate::task::Task;

/// What is proposed for an agent that starts over after a usage limit. Without it, the agent gets
/// only the first prompt, as if nothing had happened.
pub const AFTER_LIMIT: &str = "The last run stopped at a usage limit. What it changed is still in \
                           the worktree. Look at that first, and go on from there.";

impl Task {
    /// What a client proposes to tell the agent in a retry, because it remembers nothing. Empty if
    /// there is nothing to say, or if the task has no prompt to add it to.
    #[must_use]
    pub fn text_for_retry(&self) -> String {
        match (&self.prompt, self.rejection()) {
            (Some(_), Some(reason)) => format!("The last attempt was rejected: {reason}"),
            (Some(_), None) if self.stopped_at_limit.is_some() => AFTER_LIMIT.to_owned(),
            _ => String::new(),
        }
    }
}

#[cfg(test)]
mod tests;
