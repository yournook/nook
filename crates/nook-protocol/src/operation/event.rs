//! What is recorded about what an agent tells Nook through its hook.

use std::path::PathBuf;

use nook_agent::{Operation, Refusal};
use serde::{Deserialize, Serialize};

/// The data of [`Event::OperationRefused`](crate::event::Event::OperationRefused). The agent of the
/// task was about to do something, and Nook refused it.
///
/// It is recorded before the agent is told, and stays when the logs are deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationRefused {
    /// What Nook [keeps](Operation::to_keep) of the operation.
    pub operation: Operation,
    /// What the agent was told.
    pub refusal: Refusal,
}

/// The data of [`Event::SessionReported`](crate::event::Event::SessionReported). The conversation
/// of the agent has another ID or another file than before in this run. Nook chose the ID, or the
/// agent said it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionReported {
    pub session: String,
    /// The file in which the agent keeps the conversation, if it has named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<PathBuf>,
}

/// The data of [`Event::AgentUnheard`](crate::event::Event::AgentUnheard). The agent of the task
/// has ended, and it never told Nook anything, not even that it had started, although agents of its
/// kind do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentUnheard {
    /// What people call the kind of the agent.
    pub agent: String,
    /// What the user can do about it, if its kind knows something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advice: Option<String>,
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{AgentUnheard, OperationRefused, SessionReported};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use nook_agent::{Operation, Refusal};

    #[must_use]
    pub fn sample_refused() -> OperationRefused {
        OperationRefused {
            operation: Operation::Command {
                command: "git push".to_owned(),
            },
            refusal: Refusal {
                reason: "It leaves the machine.".to_owned(),
                instead: "Commit it.".to_owned(),
            },
        }
    }

    #[must_use]
    pub fn all() -> Vec<Response> {
        let reported = SessionReported {
            session: "caca5620".to_owned(),
            transcript: None,
        };
        let with_file = SessionReported {
            transcript: Some("/home/me/.claude/projects/app/caca5620.jsonl".into()),
            ..reported.clone()
        };
        let unheard = AgentUnheard {
            agent: "The Other Agent".to_owned(),
            advice: Some("turn its hooks on".to_owned()),
        };
        vec![
            sample_recorded(29, Event::OperationRefused(sample_refused())),
            sample_recorded(30, Event::SessionReported(reported)),
            sample_recorded(31, Event::AgentUnheard(unheard)),
            sample_recorded(32, Event::SessionReported(with_file)),
        ]
    }
}
