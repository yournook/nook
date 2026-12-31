use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// What nook put in the worktree, so that cleaning the task can tell it from the work of the agent.
/// The last one counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreePrepared {
    pub copied: Vec<CopiedFile>,
    pub shared: Vec<SharedLink>,
    /// `None` if no `worktree.setup` has ended yet or there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<MadeBySetup>,
    /// The commits that `worktree.setup` brought into the submodules before any agent was there,
    /// and that no remote is known to have. They and all that they lead to do not keep the
    /// worktree.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub in_submodules: Vec<String>,
}

/// The untracked files after `worktree.setup` that Git does not ignore.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeBySetup {
    pub entries: Vec<MadeEntry>,
    pub files: Vec<CopiedFile>,
    pub links: Vec<SharedLink>,
    /// The directories of which nook did not record every file.
    pub directories: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeEntry {
    /// The line for the `.gitignore` in the root of the repository that makes Git ignore it.
    pub ignore: String,
    /// Whether nook did not record every file in it. Whatever is changed in there is then no part
    /// of the change.
    pub as_a_whole: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopiedFile {
    /// Relative to the worktree.
    pub path: PathBuf,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedLink {
    pub path: PathBuf,
    pub target: PathBuf,
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{CopiedFile, MadeBySetup, MadeEntry, SharedLink, WorktreePrepared};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    #[must_use]
    pub fn all() -> Vec<Response> {
        let prepared = WorktreePrepared {
            copied: vec![CopiedFile {
                path: ".env".into(),
                sha256: "5ec2e7".to_owned(),
            }],
            shared: vec![SharedLink {
                path: "target".into(),
                target: "/repo/target".into(),
            }],
            made: None,
            in_submodules: Vec::new(),
        };
        let made = MadeBySetup {
            entries: sample_entries(),
            files: vec![CopiedFile {
                path: "shelf.egg-info/PKG-INFO".into(),
                sha256: "ba5e".to_owned(),
            }],
            links: vec![SharedLink {
                path: "shelf.egg-info/latest".into(),
                target: "PKG-INFO".into(),
            }],
            directories: vec!["node_modules".into()],
        };
        let after_setup = WorktreePrepared {
            made: Some(made),
            in_submodules: vec!["c0de".to_owned()],
            ..prepared.clone()
        };
        vec![
            sample_recorded(12, Event::WorktreePrepared(prepared)),
            sample_recorded(13, Event::WorktreePrepared(after_setup)),
        ]
    }

    #[must_use]
    pub fn sample_entries() -> Vec<MadeEntry> {
        let entry = |ignore: &str, as_a_whole| MadeEntry {
            ignore: ignore.to_owned(),
            as_a_whole,
        };
        vec![
            entry("/node_modules/", true),
            entry("/shelf.egg-info/", false),
        ]
    }
}
