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
    /// [`LeftProcess::started`](crate::event::LeftProcess::started) says it. By the time the next
    /// daemon reads this, the group can have ended, and another one can have the ID. `None` if the
    /// system did not say it, or if an older version of Nook recorded the group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leader_started: Option<String>,
    /// The same for the group `beside` it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside_started: Option<String>,
    /// The mark of the file that everything has open that the step starts, see
    /// [`left`](crate::left). It proves the group also once its leader has ended. `None` if the
    /// system did not say it, or if an older version of Nook recorded the group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<String>,
    /// The same for the group `beside` it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside_mark: Option<String>,
}

/// The process that leads a process group, and by what the next daemon knows the group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Leader {
    /// The ID of the process, which is that of the group.
    pub(crate) pgid: u32,
    /// As [`ProcessGroupStarted::leader_started`].
    pub(crate) started: Option<String>,
    /// As [`ProcessGroupStarted::mark`].
    pub(crate) mark: Option<String>,
}

impl ProcessGroupStarted {
    /// The group that `leader` leads and the one `beside` it, both started in the boot `boot_id`.
    pub(crate) fn new(leader: Leader, boot_id: String, beside: Option<Leader>) -> Self {
        let beside_id = beside.as_ref().map(|beside| beside.pgid);
        let (beside_started, beside_mark) =
            beside.map_or((None, None), |beside| (beside.started, beside.mark));
        Self {
            pgid: leader.pgid,
            boot_id,
            beside: beside_id,
            leader_started: leader.started,
            beside_started,
            mark: leader.mark,
            beside_mark,
        }
    }

    pub(crate) fn leader(&self) -> Leader {
        Leader {
            pgid: self.pgid,
            started: self.leader_started.clone(),
            mark: self.mark.clone(),
        }
    }

    pub(crate) fn leader_beside(&self) -> Option<Leader> {
        self.beside.map(|pgid| Leader {
            pgid,
            started: self.beside_started.clone(),
            mark: self.beside_mark.clone(),
        })
    }

    /// The leader of this group and that of the one beside it.
    pub(crate) fn leaders(&self) -> impl Iterator<Item = Leader> {
        [self.leader()].into_iter().chain(self.leader_beside())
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
    use super::{Leader, ProcessGroupStarted};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn all() -> Vec<Response> {
        let leader = |pgid: u32, started: Option<&str>| Leader {
            pgid,
            started: started.map(str::to_owned),
            // An older version of Nook recorded neither.
            mark: started.map(|_| format!("pipe:[{pgid}]")),
        };
        let started = |leader, beside| {
            let started = ProcessGroupStarted::new(leader, "b007".to_owned(), beside);
            Event::ProcessGroupStarted(started)
        };
        let agent = leader(4444, Some("b007 8675309"));
        let gate = leader(4545, Some("b007 8675310"));
        vec![
            sample_recorded(11, started(leader(4242, None), None)),
            sample_recorded(12, started(leader(4343, None), Some(leader(4242, None)))),
            sample_recorded(13, started(agent.clone(), None)),
            sample_recorded(14, started(gate, Some(agent))),
        ]
    }
}
