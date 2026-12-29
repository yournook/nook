//! What is recorded about a task that a lead made.

use serde::{Deserialize, Serialize};

use crate::project::ProjectName;

/// The lead that made a task, in [`TaskCreated`](crate::event::TaskCreated). It is written together
/// with the task, so a call that comes again finds the task that it has already made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByLead {
    /// The project whose lead it is.
    pub project: ProjectName,
    /// What people called that project then.
    pub label: String,
    /// The number of the conversation in which it was made.
    pub conversation: u32,
    /// The ID of the call with which the agent asked for it.
    pub call: String,
}

impl ByLead {
    /// Who made the task, for a person.
    #[must_use]
    pub fn describe(&self) -> String {
        format!(
            "from the lead of {}, conversation {}",
            self.label, self.conversation
        )
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::ByLead;

    pub(crate) fn sample_by_lead() -> ByLead {
        ByLead {
            project: "app-k3x9".parse().unwrap(),
            label: "app".to_owned(),
            conversation: 2,
            call: "toolu_01A".to_owned(),
        }
    }
}
