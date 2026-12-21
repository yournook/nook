//! What is recorded about the processes of a task.

use serde::{Deserialize, Serialize};

#[cfg(doc)]
use crate::event::Event;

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
}

#[cfg(test)]
pub(crate) mod samples {
    use super::ProcessGroupStarted;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn all() -> Vec<Response> {
        vec![sample_recorded(
            11,
            Event::ProcessGroupStarted(ProcessGroupStarted {
                pgid: 4242,
                boot_id: "b007".to_owned(),
            }),
        )]
    }
}
