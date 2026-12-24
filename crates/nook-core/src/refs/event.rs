//! What is recorded about changed refs.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
use crate::task::TaskId;

/// The data of [`Event::RefsChanged`]. Refs other than the task branch, or shared Git
/// settings, changed while the agent or the checks ran.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefsChanged {
    /// Every changed ref that a person has to look at, ordered by name.
    pub changes: Vec<RefChange>,
    /// The branches that only moved forward to what the remote has, ordered by name. They are
    /// no signal. Events older than this field have none. In an event, this or `changes` has
    /// something.
    #[serde(default)]
    pub pulled: Vec<RefChange>,
    /// What Nook heard of the agent of the run. Events older than this field do not tell.
    #[serde(default)]
    pub heard: HeardOfRefs,
}

/// Whether an agent told Nook of an operation that can change a branch or a tag. What a script
/// or a program does when it runs is not heard.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeardOfRefs {
    /// It told of one.
    Change,
    /// It told Nook what it does, and nothing of that can, or no agent ran.
    NoChange,
    /// Nook does not know what it did, because it has no kind or said nothing.
    #[default]
    Nothing,
}

/// What the refs and the Git settings were before the agent or the checks of a run started,
/// for a daemon that starts after the one that ran it stopped, so that it can compare them as
/// that one would have. The store keeps it [until the run ends](EventStore::keep_refs_read).
///
/// It is also the data of [`Event::RefsRead`], which is not recorded anymore. An older nook
/// recorded it in every run, so databases have it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefsRead {
    /// The last event that was recorded when the tasks were read, which tells the states
    /// they had then.
    pub(crate) as_of: u64,
    /// What each ref held, by its full name, and the default branch, as in [`RefChange`].
    pub(crate) refs: BTreeMap<String, String>,
    /// Each setting, by a name without logins, with a hash of its value.
    pub(crate) settings: BTreeMap<String, String>,
}

/// One branch or tag in [`RefsChanged`], or one Git setting that every task of
/// the repository shares or that only the worktree of the task has.
///
/// A ref holds the hash of a commit, or of the tag object for an annotated tag.
/// A symbolic ref holds `ref: ` and the name of the ref it points to. A setting
/// holds a hash of its value, because the value can be a secret.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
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
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_refs_changed(
        &mut self,
        id: TaskId,
        changed: RefsChanged,
    ) -> Result<(), Error> {
        self.record(id, Event::RefsChanged(changed))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{HeardOfRefs, RefChange, RefsChanged, RefsRead};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn all() -> Vec<Response> {
        vec![
            sample_recorded(
                13,
                Event::RefsChanged(RefsChanged {
                    changes: vec![RefChange {
                        name: "refs/heads/main".to_owned(),
                        old: Some("ba5e".to_owned()),
                        new: None,
                    }],
                    pulled: vec![RefChange {
                        name: "refs/heads/next".to_owned(),
                        old: Some("ba5e".to_owned()),
                        new: Some("c0ffee".to_owned()),
                    }],
                    heard: HeardOfRefs::NoChange,
                }),
            ),
            sample_recorded(
                12,
                Event::RefsRead(RefsRead {
                    as_of: 11,
                    refs: [("refs/heads/main", "ba5e"), ("the default branch", "main")]
                        .map(|(name, value)| (name.to_owned(), value.to_owned()))
                        .into(),
                    settings: [("config core.bare".to_owned(), "sha256:0ff".to_owned())].into(),
                }),
            ),
        ]
    }
}
