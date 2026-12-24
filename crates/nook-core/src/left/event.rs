//! What is recorded about the processes that a step left.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
use crate::task::TaskId;

/// The data of [`Event::ProcessesLeft`]. The setup, the agent, a check, or the teardown of the
/// task has ended, and something that it started still ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessesLeft {
    /// The step within its run: `setup`, `agent`, `check-<number>`, or `teardown`.
    pub step: String,
    /// The processes. Empty if Nook could not find out which ones.
    pub processes: Vec<LeftProcess>,
}

/// A process that still ran when its step had ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftProcess {
    /// The ID of the process. Once it has ended, another one can have the same.
    pub pid: u32,
    /// Its program and arguments, cut off if they are long.
    pub command: String,
}

impl EventStore {
    /// Records that a step of a task left processes.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_processes_left(&mut self, id: TaskId, left: ProcessesLeft) -> Result<(), Error> {
        self.record(id, Event::ProcessesLeft(left))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{LeftProcess, ProcessesLeft};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn sample_process() -> LeftProcess {
        LeftProcess {
            pid: 4242,
            command: "java GradleDaemon".to_owned(),
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        vec![sample_recorded(
            24,
            Event::ProcessesLeft(ProcessesLeft {
                step: "check-1".to_owned(),
                processes: vec![sample_process()],
            }),
        )]
    }
}
