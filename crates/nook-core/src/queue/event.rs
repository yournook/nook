//! What is recorded when the user changes a task that waits to start.
//! [`EventStore::reschedule`](crate::store::EventStore::reschedule) records it, because it also
//! decides there what starts to wait or stops waiting.

use serde::{Deserialize, Serialize};

use super::Priority;
use crate::task::TaskId;

/// The data of [`Event::Rescheduled`](crate::event::Event::Rescheduled). The user changed the
/// priority of a task that waits to start, what it waits for, or its agent. The first two are
/// here as they are from then on, also the one that stayed the same.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rescheduled {
    pub priority: Priority,
    /// The tasks that the user wants done before it starts.
    pub after: Vec<TaskId>,
    /// Whether the user named the priority, also if it stayed the same. The labels of the
    /// issue do not change it from then on. `false` in events older than this field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sets_priority: bool,
    /// The name of the agent for the run that has not started, if the user named one. `None`
    /// in events older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

#[cfg(test)]
pub(crate) mod samples {
    use super::Rescheduled;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::queue::Priority;
    use crate::task::TaskId;

    pub(crate) fn all() -> Vec<Response> {
        let rescheduled = Rescheduled {
            priority: Priority::Urgent,
            after: vec![TaskId::new(5).unwrap()],
            sets_priority: true,
            agent: Some("reviewer".to_owned()),
        };
        vec![sample_recorded(33, Event::Rescheduled(rescheduled))]
    }
}
