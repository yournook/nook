use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Place {
    /// The log of a step of the task, or of a check on GitHub.
    Log {
        name: String,
        /// The run of the task, counted from 1. `None` for a check on GitHub.
        run: Option<u32>,
        /// A step has one for the standard output and one for the standard error.
        files: Vec<PathBuf>,
    },
    File {
        /// The path in the repository.
        path: String,
        line: Option<u32>,
    },
    /// The last message of the agent, with its note if it left one.
    Message {
        /// The run of the agent, counted from 1.
        run: u32,
    },
    Diff,
    /// The page of its pull request, or of a check of that.
    Page {
        url: String,
    },
    Worktree {
        path: PathBuf,
    },
}
