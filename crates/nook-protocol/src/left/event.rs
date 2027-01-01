use serde::{Deserialize, Serialize};

/// The data of [`Event::ProcessesLeft`](crate::event::Event::ProcessesLeft). A step of the task has
/// ended, and something that it started still ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessesLeft {
    /// This is `setup`, `agent`, `check-<number>`, or `teardown`.
    pub step: String,
    /// This is empty if Nook could not find out which ones.
    pub processes: Vec<LeftProcess>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftProcess {
    /// Once the process has ended, another one can have the same ID.
    pub pid: u32,
    /// With its arguments, cut off if they are long.
    pub command: String,
    /// When it started, in the words of the system. A later process can have the same ID, so
    /// without this nothing takes the process for one of the task. `None` if it may be another
    /// program, which happens [after a crash](crate::recovery), or if an older version of Nook
    /// recorded it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<String>,
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{LeftProcess, ProcessesLeft};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    #[must_use]
    pub fn sample_process() -> LeftProcess {
        LeftProcess {
            pid: 4242,
            command: "java GradleDaemon".to_owned(),
            started: None,
        }
    }

    #[must_use]
    pub fn all() -> Vec<Response> {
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
