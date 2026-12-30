//! Where a person sees what happened.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// A place where something about a [`Cause`](super::Cause) can be seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Place {
    /// The log of a step of the task, or of a check on GitHub.
    Log {
        /// What people call the step or the check.
        name: String,
        /// The run of the task, counted from 1. `None` for a check on GitHub.
        run: Option<u32>,
        /// Its files. A step has one for the standard output and one for the standard error.
        files: Vec<PathBuf>,
    },
    /// A file that the task changed.
    File {
        /// The path in the repository.
        path: String,
        /// The line, if it is about one.
        line: Option<u32>,
    },
    /// The last message of the agent, with its note if it left one.
    Message {
        /// The run of the agent, counted from 1.
        run: u32,
    },
    /// What the task changed.
    Diff,
    /// The page of its pull request, or of a check of that.
    Page {
        /// The address.
        url: String,
    },
    /// The worktree of the task.
    Worktree {
        /// The directory.
        path: PathBuf,
    },
}
