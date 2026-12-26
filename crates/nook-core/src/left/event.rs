//! What is recorded about the processes that a step left.

use std::collections::HashMap;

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
    /// When it started, in the words of the system. Together with the ID, it tells the process
    /// from a later one, so without it nothing takes the process for one of the task. `None` if it may
    /// be another program, which happens [after a crash](crate::recovery), or if an older version of
    /// Nook recorded it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<String>,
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

    /// The processes that the steps of each task left, for every task of the project.
    ///
    /// # Errors
    ///
    /// Fails if SQLite fails, or if a stored event cannot be read.
    pub(crate) fn processes_left(&self) -> Result<HashMap<TaskId, Vec<LeftProcess>>, Error> {
        let mut processes: HashMap<_, Vec<_>> = HashMap::new();
        for recorded in self.events_of_kind("processes_left")? {
            if let Event::ProcessesLeft(left) = recorded.event {
                let of_task = processes.entry(recorded.task).or_default();
                of_task.extend(left.processes);
            }
        }
        Ok(processes)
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
            started: None,
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        let process = LeftProcess {
            started: Some("Fri Dec 25 09:01:02 2026".to_owned()),
            ..sample_process()
        };
        vec![sample_recorded(
            24,
            Event::ProcessesLeft(ProcessesLeft {
                step: "check-1".to_owned(),
                processes: vec![process],
            }),
        )]
    }
}
