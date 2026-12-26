//! What is recorded about a prepared worktree.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
use crate::task::TaskId;

/// The data of [`Event::WorktreePrepared`]: what nook put in the worktree, so
/// that cleaning the task can tell it from the work of the agent. The last one counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreePrepared {
    /// The files copied for `worktree.copy`.
    pub copied: Vec<CopiedFile>,
    /// The symlinks made for `worktree.shared`.
    pub shared: Vec<SharedLink>,
    /// What `worktree.setup` made, or `None` if no setup has ended yet or there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<MadeBySetup>,
    /// The commits that `worktree.setup` brought into the submodules before any agent was in the
    /// worktree: those that a branch, a tag, or something else names in a repository that was not
    /// there before it, and that no remote is known to have. The setup got them from somewhere
    /// else, so they and all that they lead to do not keep the worktree. Usually there are none,
    /// except in a shallow submodule.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub in_submodules: Vec<String>,
}

/// The untracked files that are in a worktree after `worktree.setup` and that Git does not
/// ignore, in [`WorktreePrepared`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeBySetup {
    /// What a person has to know about them, sorted by path.
    pub entries: Vec<MadeEntry>,
    /// The files, each with its content.
    pub files: Vec<CopiedFile>,
    /// The symlinks.
    pub links: Vec<SharedLink>,
    /// The directories of which nook did not record every file.
    pub directories: Vec<PathBuf>,
}

/// A file or a directory that the setup made, in [`MadeBySetup`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeEntry {
    /// The line for the `.gitignore` in the root of the repository that makes Git ignore it.
    pub ignore: String,
    /// Whether nook recorded a directory and not every file in it. Whatever is changed in
    /// there is then no part of the change either.
    pub as_a_whole: bool,
}

/// One file in [`WorktreePrepared`], copied by nook or made by the setup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopiedFile {
    /// The path of the file, relative to the worktree.
    pub path: PathBuf,
    /// The SHA-256 of its content when the preparation ended, in hexadecimal.
    pub sha256: String,
}

/// One symlink in [`WorktreePrepared`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedLink {
    /// The path of the link, relative to the worktree.
    pub path: PathBuf,
    /// What it points to: a directory of the repository, or whatever the setup chose.
    pub target: PathBuf,
}

impl EventStore {
    /// Records what nook put in the worktree of a task.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_prepared(
        &mut self,
        id: TaskId,
        prepared: WorktreePrepared,
    ) -> Result<(), Error> {
        self.record(id, Event::WorktreePrepared(prepared))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{CopiedFile, MadeBySetup, MadeEntry, SharedLink, WorktreePrepared};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn all() -> Vec<Response> {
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

    pub(crate) fn sample_entries() -> Vec<MadeEntry> {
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
