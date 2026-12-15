//! Error type shared across nook.

use std::path::PathBuf;

use tracing_subscriber::filter::ParseError;

use crate::config::ConfigIssue;

/// An error that nook reports to the user.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The home directory of the current user could not be determined.
    #[error("could not find the home directory")]
    HomeDirNotFound,
    /// The `NOOK_LOG` environment variable could not be read.
    #[error("could not read NOOK_LOG")]
    ReadLogFilter(#[source] std::env::VarError),
    /// The `NOOK_LOG` environment variable holds an invalid filter.
    #[error("invalid NOOK_LOG value {value:?}: {reason}")]
    InvalidLogFilter { value: String, reason: ParseError },
    /// The log file could not be created or opened.
    #[error("could not open the log file {}", path.display())]
    OpenLogFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A global logger was already installed.
    #[error("could not install the logger")]
    InstallLogger(#[source] tracing::subscriber::SetGlobalDefaultError),
    /// A git command could not be run or exited with an unexpected failure.
    #[error("git {command} failed: {detail}")]
    Git { command: String, detail: String },
    /// A local branch does not exist in the repository.
    #[error("the local branch {branch:?} does not exist in this repository")]
    BranchNotFound { branch: String },
    /// No default branch could be determined for the repository.
    #[error(
        "could not determine the default branch: none of origin/HEAD, \
         init.defaultBranch, main or master exists as a local branch"
    )]
    DefaultBranchNotFound,
    /// The branch has no `nook.toml` at the repository root.
    #[error(
        "no nook.toml found at the root of {branch:?}; commit one to that branch \
         (nook reads it from there and never from a worktree)"
    )]
    ConfigNotFound { branch: String },
    /// `nook.toml` is not valid. Holds every problem found.
    #[error("invalid nook.toml:\n{}", format_issues(.0))]
    InvalidConfig(Vec<ConfigIssue>),
}

fn format_issues(issues: &[ConfigIssue]) -> String {
    issues
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}
