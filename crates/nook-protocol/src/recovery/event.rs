use serde::{Deserialize, Serialize};

/// After a crash, the daemon that starts next stops the process group of a setup, an agent, or a
/// check. The boot ID tells whether the group ID still names that group: after a reboot it may name
/// an unrelated one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessGroupStarted {
    pub pgid: u32,
    pub boot_id: String,
    /// As [`LeftProcess::started`](crate::event::LeftProcess::started) says it. By the time the
    /// next daemon reads this, the group can have ended, and another one can have the ID. `None` if
    /// the system did not say it, or if an older version of Nook recorded the group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leader_started: Option<String>,
    /// The mark of the file that everything has open that the step starts, see
    /// [`left`](crate::left). It proves the group also once its leader has ended. `None` as in
    /// `leader_started`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<String>,
    /// What the group does, such as `agent` or `teardown`. The logs of the step begin with it.
    /// `None` if an older version of Nook recorded the group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leader {
    pub pgid: u32,
    pub started: Option<String>,
    pub mark: Option<String>,
}

impl ProcessGroupStarted {
    #[must_use]
    pub fn new(leader: Leader, boot_id: String) -> Self {
        Self {
            pgid: leader.pgid,
            boot_id,
            leader_started: leader.started,
            mark: leader.mark,
            step: None,
        }
    }

    #[must_use]
    pub fn of_step(self, step: String) -> Self {
        Self {
            step: Some(step),
            ..self
        }
    }

    #[must_use]
    pub fn leader(&self) -> Leader {
        Leader {
            pgid: self.pgid,
            started: self.leader_started.clone(),
            mark: self.mark.clone(),
        }
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{Leader, ProcessGroupStarted};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    #[must_use]
    pub fn all() -> Vec<Response> {
        let leader = |pgid: u32, started: Option<&str>| Leader {
            pgid,
            started: started.map(str::to_owned),
            // An older version of Nook recorded neither.
            mark: started.map(|_| format!("pipe:[{pgid}]")),
        };
        let started = |leader| ProcessGroupStarted::new(leader, "b007".to_owned());
        let of_step = started(leader(4444, Some("b007 8675309"))).of_step("agent".to_owned());
        let events = [(11, started(leader(4242, None))), (13, of_step)];
        let recorded = |(seq, started)| sample_recorded(seq, Event::ProcessGroupStarted(started));
        events.map(recorded).into()
    }
}
