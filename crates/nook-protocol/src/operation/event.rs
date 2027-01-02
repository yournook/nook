use std::path::PathBuf;

use nook_agent::{Operation, Refusal};
use serde::{Deserialize, Serialize};

/// The data of [`Event::OperationRefused`](crate::event::Event::OperationRefused). It is recorded
/// before the agent is told, and stays when the logs are deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationRefused {
    /// What Nook [keeps](Operation::to_keep) of it.
    pub operation: Operation,
    pub refusal: Refusal,
}

/// The data of [`Event::SessionReported`](crate::event::Event::SessionReported). The conversation
/// of the agent has another ID or another file than before in this run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionReported {
    pub session: String,
    /// This is there if the agent has named the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<PathBuf>,
}

/// The data of [`Event::AgentUnheard`](crate::event::Event::AgentUnheard). The agent has ended and
/// never told Nook anything, not even that it had started, although agents of its kind do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentUnheard {
    pub agent: String,
    /// What the user can do about it, if its kind knows something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advice: Option<String>,
}

/// The data of [`Event::EndAnnounced`](crate::event::Event::EndAnnounced). The agent is told that
/// its time is nearly over, and asked to end by itself. It is recorded before that.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndAnnounced {}

/// The data of [`Event::DoneSaid`](crate::event::Event::DoneSaid). The agent had been told that its
/// time is nearly over, in this run or an earlier one, and ended its last message with
/// [`DONE`](crate::note::DONE).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoneSaid {}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{AgentUnheard, DoneSaid, EndAnnounced, OperationRefused, SessionReported};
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
            sample_recorded(33, Event::EndAnnounced(EndAnnounced {})),
            sample_recorded(34, Event::DoneSaid(DoneSaid {})),
        ]
    }
}
