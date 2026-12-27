//! What is recorded about a stop of the automatic retries. That they are stopped is not: it follows
//! from how the runs ended.

use serde::{Deserialize, Serialize};

/// The data of [`Event::RetriesAllowed`](crate::event::Event::RetriesAllowed). A person allowed the
/// automatic retries of the project again. It belongs to the task whose failure stopped them,
/// because each event has a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetriesAllowed {}

/// The data of [`Event::RetryTakenOver`](crate::event::Event::RetryTakenOver). A person asked for a
/// retry or a resume of the task while Nook let it wait for an automatic one. The run that waits is
/// that of the person from then on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryTakenOver {
    /// What they decided about the conversation in which its agent was to go on. Without it, all
    /// is as Nook had planned: the agent goes on in it, and begins a new one if it is gone by then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<TakenConversation>,
}

/// What becomes of the conversation of a run that a person takes over with a resume.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TakenConversation {
    /// The agent goes on in it. If it is gone by then, the person is asked, as after any other
    /// resume.
    OrAsk,
    /// It was gone already, and they wanted a new one in that case.
    Gone,
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{RetriesAllowed, RetryTakenOver, TakenConversation};
    use crate::event::{Event, StateChanged};
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::retry_stop::RunEnd;
    use crate::store::fixture::change;
    use crate::task::TaskState;

    pub(crate) fn all() -> Vec<Response> {
        let failed = StateChanged {
            run_end: Some(RunEnd::Failed),
            ..change(TaskState::Preparing, TaskState::Error, "the setup failed")
        };
        let passed = StateChanged {
            run_end: Some(RunEnd::Passed),
            ..change(TaskState::Verifying, TaskState::Passed, "checks passed")
        };
        let taken = |conversation| Event::RetryTakenOver(RetryTakenOver { conversation });
        vec![
            sample_recorded(43, Event::StateChanged(failed)),
            sample_recorded(44, Event::StateChanged(passed)),
            sample_recorded(45, Event::RetriesAllowed(RetriesAllowed {})),
            sample_recorded(46, taken(None)),
            sample_recorded(47, taken(Some(TakenConversation::OrAsk))),
            sample_recorded(48, taken(Some(TakenConversation::Gone))),
        ]
    }
}
