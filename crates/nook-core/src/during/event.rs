//! What is recorded about the gates that run before an agent ends.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::{AgentNote, Event};
use crate::store::EventStore;
use crate::task::TaskId;

/// The data of [`Event::AgentSentBack`]. The agent of the task was about to end, and Nook sent it
/// back to its work, because gates did not pass then.
///
/// It is recorded before the agent is told. It says nothing about the result of the task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSentBack {
    /// The names of the gates that did not pass, in the order in which they ran. Never empty.
    pub gates: Vec<String>,
    /// The note in the message with which the agent was about to end, if there is one. It counts
    /// until the agent leaves another one in the same run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<AgentNote>,
}

/// The data of [`Event::GateWithoutResult`]. The agent of the task was about to end, and a gate
/// that should have run then did not finish or could not run. The agent is not told, so a person
/// has to see it: the gate can use up the time of the agent each time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateWithoutResult {
    /// The name of the gate.
    pub gate: String,
    /// Why there is no result, as a sentence without its end.
    pub reason: String,
}

impl EventStore {
    /// Records that the agent of a task was sent back to its work.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_sent_back(
        &mut self,
        id: TaskId,
        sent_back: AgentSentBack,
    ) -> Result<(), Error> {
        self.record(id, Event::AgentSentBack(sent_back))
    }

    /// Records that a gate had no result when the agent of a task was about to end.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_no_result(
        &mut self,
        id: TaskId,
        gate: GateWithoutResult,
    ) -> Result<(), Error> {
        self.record(id, Event::GateWithoutResult(gate))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{AgentSentBack, GateWithoutResult};
    use crate::event::{AgentNote, Event};
    use crate::note::event::samples::sample_note;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn sample_no_result() -> GateWithoutResult {
        GateWithoutResult {
            gate: "test".to_owned(),
            reason: "it did not finish in 1m".to_owned(),
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        let sent_back = AgentSentBack {
            gates: vec!["fmt".to_owned(), "clippy".to_owned()],
            note: Some(AgentNote {
                before_sent_back: true,
                ..sample_note()
            }),
        };
        vec![
            sample_recorded(33, Event::AgentSentBack(sent_back)),
            sample_recorded(34, Event::GateWithoutResult(sample_no_result())),
        ]
    }
}
