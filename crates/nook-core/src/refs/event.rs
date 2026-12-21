//! What is recorded about changed refs.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
#[cfg(doc)]
use crate::store::StoreError;
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::TaskId;

/// The data of [`Event::RefsChanged`]. Refs other than the task branch, or shared Git
/// settings, changed while the agent or the checks ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefsChanged {
    /// Every changed ref, ordered by name. Never empty.
    pub changes: Vec<RefChange>,
}

/// One branch or tag in [`RefsChanged`], or one Git setting that every task of
/// the repository shares or that only the worktree of the task has.
///
/// A ref holds the hash of a commit, or of the tag object for an annotated tag.
/// A symbolic ref holds `ref: ` and the name of the ref it points to. A setting
/// holds a hash of its value, because the value can be a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefChange {
    /// The full name, such as `refs/heads/main`. The name of a setting does not
    /// start with `refs/`.
    pub name: String,
    /// What the ref held before the agent started, or `None` if it did not
    /// exist.
    pub old: Option<String>,
    /// What the ref held after the agent ended, or `None` if it was deleted.
    pub new: Option<String>,
}

impl fmt::Display for RefChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = &self.name;
        match (&self.old, &self.new) {
            _ if !name.starts_with("refs/") => write!(f, "{name} changed"),
            (Some(old), Some(new)) => write!(f, "{name} moved from {old} to {new}"),
            (None, Some(new)) => write!(f, "{name} was created at {new}"),
            (Some(old), None) => write!(f, "{name} was deleted at {old}"),
            (None, None) => write!(f, "{name} did not change"),
        }
    }
}

impl EventStore {
    /// Records that refs other than the task branch, or shared Git settings,
    /// changed while the agent or the checks of a task ran.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub(crate) fn record_refs_changed(
        &mut self,
        id: TaskId,
        changed: RefsChanged,
    ) -> Result<(), Error> {
        self.record(id, &Event::RefsChanged(changed))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{RefChange, RefsChanged};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn all() -> Vec<Response> {
        vec![sample_recorded(
            13,
            Event::RefsChanged(RefsChanged {
                changes: vec![RefChange {
                    name: "refs/heads/main".to_owned(),
                    old: Some("ba5e".to_owned()),
                    new: None,
                }],
            }),
        )]
    }
}
