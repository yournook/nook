use std::collections::BTreeMap;
use std::fmt;

use nook_words::say;
use serde::{Deserialize, Serialize};

/// Refs other than the task branch, or shared Git settings, changed while the agent or the checks
/// ran.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefsChanged {
    /// Those that a person has to look at, ordered by name.
    pub changes: Vec<RefChange>,
    /// Those that only moved forward to what the remote has, ordered by name. They are no signal.
    /// In an event, this or `changes` has something.
    pub pulled: Vec<RefChange>,
    pub heard: HeardOfRefs,
}

/// What a script or a program does when it runs is not heard.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeardOfRefs {
    Change,
    NoChange,
    /// Nook does not know, because the agent has no kind or said nothing.
    #[default]
    Nothing,
}

/// What the refs and the Git settings were before the agent or the checks of a run started, so that
/// a daemon that starts later can compare them. It is no event: the store keeps it until the run
/// ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefsRead {
    /// The last event when the tasks were read, which tells the states they had then.
    pub as_of: u64,
    /// By the full name, also the default branch, as in [`RefChange`].
    pub refs: BTreeMap<String, String>,
    /// By a name without logins, with a hash of its value.
    pub settings: BTreeMap<String, String>,
}

/// A ref holds the hash of a commit, or of the tag object for an annotated tag. A symbolic ref
/// holds `ref: ` and the name of the ref it points to. A setting holds a hash of its value, because
/// the value can be a secret.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RefChange {
    /// The full name, such as `refs/heads/main`. That of a setting does not start with `refs/`.
    pub name: String,
    /// Before the agent started, or `None` if the ref did not exist.
    pub old: Option<String>,
    /// After the agent ended, or `None` if the ref was deleted.
    pub new: Option<String>,
}

impl fmt::Display for RefChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = &self.name;
        match (&self.old, &self.new) {
            _ if !name.starts_with("refs/") => f.write_str(&say!("{name} changed", name)),
            (Some(old), Some(new)) => {
                f.write_str(&say!("{name} moved from {old} to {new}", name, old, new))
            }
            (None, Some(new)) => f.write_str(&say!("{name} was created at {new}", name, new)),
            (Some(old), None) => f.write_str(&say!("{name} was deleted at {old}", name, old)),
            (None, None) => f.write_str(&say!("{name} did not change", name)),
        }
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{HeardOfRefs, RefChange, RefsChanged};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    #[must_use]
    pub fn all() -> Vec<Response> {
        vec![sample_recorded(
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
        )]
    }
}
