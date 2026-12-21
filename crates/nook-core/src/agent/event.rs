//! What is recorded about the start of an agent.

use serde::{Deserialize, Serialize};

#[cfg(doc)]
use crate::event::Event;

/// The data of [`Event::AgentPrompted`]. There is no such event for an
/// interactive agent that was started without a prompt.
///
/// The whole text for the agent was put together, right before its start.
///
/// The settings can change while a task is queued, so the text is known only
/// once the task has left the queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPrompted {
    /// The name of the agent.
    pub agent: String,
    /// The whole text: the `prompt` of the agent with what the user wrote in
    /// place of `{task}`, and after it [`FORM`](crate::note::FORM) if nobody talks to the
    /// agent.
    pub prompt: String,
}

#[cfg(test)]
pub(crate) mod samples {
    use super::AgentPrompted;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn all() -> Vec<Response> {
        vec![sample_recorded(
            14,
            Event::AgentPrompted(AgentPrompted {
                agent: "plain".to_owned(),
                prompt: "/skill fix \"it\"".to_owned(),
            }),
        )]
    }
}
