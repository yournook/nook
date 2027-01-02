use serde::{Deserialize, Serialize};

use crate::base::StartedBase;
use crate::task::TaskId;

/// Recorded once, also for a task that runs several times.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeCreated {
    /// The task branch started at it, and the changes of every run are counted against it.
    pub base_commit: String,
    /// The commit has their changes, because this task needs them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contains: Vec<TaskId>,
    /// The commit that GitHub named, if the task started with it because the base branch here did
    /// not have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_github: Option<String>,
    /// Why it started there, if it is a commit of the base branch. An older nook did not record it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<StartedBase>,
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::WorktreeCreated;
    use crate::base::{StartedBase, StartedFrom};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::task::TaskId;

    #[must_use]
    pub fn all() -> Vec<Response> {
        vec![sample_recorded(
            20,
            Event::WorktreeCreated(WorktreeCreated {
                base_commit: "ba5e".to_owned(),
                contains: vec![TaskId::new(5).unwrap(), TaskId::new(6).unwrap()],
                from_github: Some("ba5e2".to_owned()),
                base: Some(StartedBase {
                    branch: "main".to_owned(),
                    from: StartedFrom::GitHub {
                        newer: 3,
                        is_from_now: true,
                    },
                }),
            }),
        )]
    }
}
