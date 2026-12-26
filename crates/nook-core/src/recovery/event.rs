//! What is recorded about the processes of a task.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
use crate::task::TaskId;

/// The data of [`Event::ProcessGroupStarted`]. A process group was started for the task: its
/// setup, agent, or check.
///
/// After a crash, the daemon that starts next stops the group, so that no
/// process of a task that is already Error keeps running. The boot ID tells
/// whether the group ID still names that group: after a reboot it may name
/// an unrelated one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessGroupStarted {
    /// The ID of the process group.
    pub pgid: u32,
    /// The ID of the boot the group was started in, from
    /// [`crate::recovery::boot_id`].
    pub boot_id: String,
    /// The ID of the group that goes on beside it, which was started before in the same boot: that
    /// of the agent while a gate runs [before it ends](crate::during).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside: Option<u32>,
    /// When the process that leads the group started, as
    /// [`LeftProcess::started`](crate::event::LeftProcess::started) says it. Only that of a teardown
    /// has it, and only if the system said it. The next daemon can read the record of a teardown
    /// long after that has ended, when another group can have the ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leader_started: Option<String>,
}

impl ProcessGroupStarted {
    /// The IDs of this group and of the one beside it.
    pub(super) fn pgids(&self) -> impl Iterator<Item = u32> {
        [self.pgid].into_iter().chain(self.beside)
    }
}

impl EventStore {
    /// Records that a process group was started for a task.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_process_group(
        &mut self,
        id: TaskId,
        started: ProcessGroupStarted,
    ) -> Result<(), Error> {
        self.record(id, Event::ProcessGroupStarted(started))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::ProcessGroupStarted;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn all() -> Vec<Response> {
        let started = |pgid, beside, leader_started: Option<&str>| {
            Event::ProcessGroupStarted(ProcessGroupStarted {
                pgid,
                boot_id: "b007".to_owned(),
                beside,
                leader_started: leader_started.map(str::to_owned),
            })
        };
        vec![
            sample_recorded(11, started(4242, None, None)),
            sample_recorded(12, started(4343, Some(4242), None)),
            sample_recorded(13, started(4444, None, Some("b007 8675309"))),
        ]
    }
}
