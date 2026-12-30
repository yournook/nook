//! What is recorded about the wait for the end of a limit. That a task waits and that it is resumed
//! are changes of its state.

use serde::{Deserialize, Serialize};

use crate::next_start::StartReason;
use crate::task::Task;

/// The data of [`Event::ResumeDeclined`](crate::event::Event::ResumeDeclined). A person does not
/// want Nook to resume the task by itself after the limit at which its agent stopped. That holds
/// until the task runs again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeDeclined {}

impl Task {
    /// Whether a person can say that Nook does not resume the task by itself: it waits for the end
    /// of a limit, or that is over and the start failed or new commits put it off.
    #[must_use]
    pub fn can_decline_resume(&self) -> bool {
        self.start_without_commits()
            .is_some_and(|next| next.why == StartReason::LimitOver)
    }

    /// Takes in that a person does not want it.
    pub(crate) fn keep_from_resuming(&mut self) {
        self.limit_wait.decline();
        self.start_failed = None;
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::ResumeDeclined;
    use crate::event::samples::change;
    use crate::event::{Event, StateChanged};
    use crate::limit_wait::LimitStep;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::task::TaskState;
    use crate::task::event::samples::sample_limit;

    #[must_use]
    pub fn all() -> Vec<Response> {
        let waits = StateChanged {
            usage_limit: Some(sample_limit()),
            limit_step: Some(LimitStep::Waits),
            ..change(TaskState::Running, TaskState::Error, "usage limit")
        };
        let unknown = StateChanged {
            usage_limit: Some(nook_agent::ReachedLimit {
                ends_at: None,
                ..sample_limit()
            }),
            ..waits.clone()
        };
        let over = StateChanged {
            resumes: true,
            limit_step: Some(LimitStep::Over),
            ..change(TaskState::Error, TaskState::Queued, "the limit is over")
        };
        let still_waits = StateChanged {
            limit_step: Some(LimitStep::StillWaits),
            ..change(TaskState::Preparing, TaskState::Error, "the setup failed")
        };
        vec![
            sample_recorded(38, Event::StateChanged(waits)),
            sample_recorded(39, Event::StateChanged(unknown)),
            sample_recorded(40, Event::StateChanged(over)),
            sample_recorded(41, Event::ResumeDeclined(ResumeDeclined {})),
            sample_recorded(42, Event::StateChanged(still_waits)),
        ]
    }
}
