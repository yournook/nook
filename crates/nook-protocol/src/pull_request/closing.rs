//! After a pull request was closed without a merge, nothing starts its task by itself until a
//! person has decided. A conversation or a recheck decides nothing, and neither does the base branch
//! that nook or the agent takes in meanwhile.

use super::{PullRequestState, PullRequestStatus};
use nook_words::say;

use crate::cause::CauseKind;
use crate::earlier::event::Update;
use crate::event::StateChanged;
use crate::status::TaskReport;
use crate::task::Task;

/// Why a task that waits for its start does not start once its pull request was closed.
/// Recorded, so it is in English. [`you_decide`] is for a person.
pub const YOU_DECIDE: &str = "its pull request was closed, so you decide";

#[must_use]
pub fn you_decide() -> &'static str {
    say!("its pull request was closed, so you decide")
}

impl Task {
    /// Whether Nook let the task wait, and does not start it anymore because its pull request was
    /// closed. A task that a person let wait starts all the same.
    #[must_use]
    pub fn is_left_in_the_queue(&self) -> bool {
        self.closed_undecided && self.queued_by().is_some()
    }

    /// Takes in `status` before it takes the place of the last one.
    pub(crate) fn note_closing(&mut self, status: &PullRequestStatus) {
        let was_closed = { self.pull_request_status.as_ref() }
            .is_some_and(|known| known.state == PullRequestState::Closed);
        if status.state != PullRequestState::Closed {
            self.closed_undecided = false;
        } else if !was_closed {
            self.closed_undecided = true;
        }
    }

    pub(crate) fn end_closing(&mut self, change: &StateChanged) {
        let does_it_again = change.retry.is_some()
            && !change.starts_conversation()
            && !change.asks_to_solve()
            && !change.is_by_nook();
        if change.to.is_closed() || does_it_again {
            self.closed_undecided = false;
        }
    }

    /// nook brings the changes of an earlier task in by itself only if the pull request of this
    /// one is not closed.
    pub(crate) fn note_update(&mut self, update: &Update) {
        if update.base.is_none() {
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

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use std::time::UNIX_EPOCH;

    use crate::event::{Event, RecordedEvent, Retry, StateChanged};
    use crate::pull_request::event::samples::{sample_pull_request, sample_status};
    use crate::pull_request::{PullRequestState, PullRequestStatus};
    use crate::task::samples::task;
    use crate::task::{Task, TaskState};
    use crate::transition::Trigger;

    #[must_use]
    pub fn after(task: &Task, event: Event) -> Task {
        let recorded = RecordedEvent {
            seq: 9,
            task: task.id,
            recorded_at: UNIX_EPOCH,
            event,
        };
        Task::after(Some(task.clone()), &recorded).unwrap()
    }

    #[must_use]
    pub fn told(task: &Task, state: PullRequestState) -> Task {
        let status = PullRequestStatus {
            state,
            ..sample_status()
        };
        after(task, Event::PullRequestObserved(Box::new(status)))
    }

    #[must_use]
    pub fn closed(state: TaskState) -> Task {
        let open = Event::PullRequestRecorded(sample_pull_request());
        told(&after(&task(state), open), PullRequestState::Closed)
    }

    #[must_use]
    pub fn retry(interactive: bool) -> Retry {
        Retry {
            prompt: None,
            agent: "fake".to_owned(),
            interactive,
            fix: Vec::new(),
        }
    }

    #[must_use]
    pub fn changed(task: &Task, trigger: Trigger, retry: Option<Retry>) -> Task {
        let mut change = StateChanged::new(task.state, trigger, "why".to_owned()).unwrap();
        change.retry = retry;
        after(task, Event::StateChanged(change))
    }

    #[must_use]
    pub fn left_in_the_queue() -> Task {
        let failed = closed(TaskState::Failed);
        changed(&failed, Trigger::AutoRetryAtLimit, Some(retry(false)))
    }
}

#[cfg(test)]
mod tests;
