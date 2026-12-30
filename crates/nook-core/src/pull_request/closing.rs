//! What a pull request that was closed without a merge means for its task: nothing starts by itself
//! until a person has decided.
//!
//! They do so with another run of the agent, with another pull request, by giving the task up, or by
//! opening the pull request again. A conversation or a recheck decides nothing.

use super::{PullRequestState, PullRequestStatus};
use crate::cause::CauseKind;
use crate::event::StateChanged;
use crate::status::TaskReport;
use crate::task::Task;

/// Why a task does not start that Nook lets wait for its start, once its pull request was closed.
pub const YOU_DECIDE: &str = "its pull request was closed, so you decide";

impl Task {
    /// Whether Nook let the task wait for its start, and does not start it anymore, because its pull
    /// request was closed. A task that a person let wait starts all the same.
    #[must_use]
    pub fn is_left_in_the_queue(&self) -> bool {
        self.closed_undecided && self.queued_by().is_some()
    }

    /// Takes in the `status` that GitHub said, before it takes the place of the last one.
    pub(crate) fn note_closing(&mut self, status: &PullRequestStatus) {
        let was_closed = { self.pull_request_status.as_ref() }
            .is_some_and(|known| known.state == PullRequestState::Closed);
        if status.state != PullRequestState::Closed {
            self.closed_undecided = false;
        } else if !was_closed {
            self.closed_undecided = true;
        }
    }

    /// Notes whether `change` decides what becomes of the task.
    pub(crate) fn end_closing(&mut self, change: &StateChanged) {
        let does_it_again = change.retry.is_some()
            && !change.starts_conversation()
            && !change.asks_to_solve()
            && !change.is_by_nook();
        if change.to.is_closed() || does_it_again {
            self.closed_undecided = false;
        }
    }
}

impl TaskReport {
    /// The same as [`Task::is_left_in_the_queue`].
    #[must_use]
    pub fn is_left_in_the_queue(&self) -> bool {
        let causes = { self.needs_you.iter() }.flat_map(|needs_you| &needs_you.causes);
        self.state.is_pending()
            && causes
                .into_iter()
                .any(|cause| cause.kind == CauseKind::PullRequestClosed)
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::tests::{changed, closed, retry};
    use crate::task::{Task, TaskState};
    use crate::transition::Trigger;

    /// A task that Nook retries and that waits for a slot, and whose pull request was closed.
    pub(crate) fn left_in_the_queue() -> Task {
        let failed = closed(TaskState::Failed);
        changed(&failed, Trigger::AutoRetryAtLimit, Some(retry(false)))
    }
}

#[cfg(test)]
mod tests;
