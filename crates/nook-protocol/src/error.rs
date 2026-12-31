//! The error type of nook.

use std::error::Error as _;
use std::fmt;
use std::path::{Path, PathBuf};

/// An error that nook reports to the user.
///
/// Only what some code tells apart is a variant of its own. All else is
/// [`Error::Other`].
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no project named \"{name}\" is registered")]
    ProjectNotFound { name: String },
    #[error(
        "the repository {} is not registered with nook; run `nook init` in it, or \
         `nook project relocate <project>` if it is the repository of a project and was moved",
        repository.display()
    )]
    ProjectNotRegistered { repository: PathBuf },
    #[error("a nook daemon is already running for {}", dir.display())]
    DaemonAlreadyRunning { dir: PathBuf },
    #[error("no task {id}")]
    TaskNotFound { id: crate::task::TaskId },
    /// A task is pushed for one request at a time.
    #[error("task {id} is being pushed; try again when that is over")]
    PushInProgress { id: crate::task::TaskId },
    /// The end of its last run is recorded, but that has not let go of the worktree. Usually it
    /// does in a moment.
    #[error("the last run of task {id} still works in its worktree")]
    RunNotOver { id: crate::task::TaskId },
    /// The checks of a task that has ended were to run again.
    #[error("{hold}, so the task was not rechecked; try again when that has changed")]
    HeldBack { hold: crate::hold::Hold },
    /// An agent or a gate was to start in a stopped project.
    #[error("{stop}; {}", crate::stop::HOW_TO_START)]
    ProjectStopped { stop: crate::stop::Stop },
    #[error(
        "the local branch {branch:?} does not exist in this repository; if it is the \
         worktree.base of nook.toml or ~/.nook/nook.toml, change it there"
    )]
    BranchNotFound { branch: String },
    #[error(
        "could not determine the default branch: none of origin/HEAD, \
         init.defaultBranch, main or master exists as a local branch"
    )]
    DefaultBranchNotFound,
    /// The event store could not be created or used, which can be over when it is tried
    /// again, such as on a full disk.
    #[error("{what}")]
    EventStore {
        what: String,
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// GitHub does not tell whether the repository is missing or hidden.
    #[error(
        "GitHub has no repository {repository} that your login can see; `gh auth status` shows the login"
    )]
    NoAccessToRepository { repository: String },
    /// GitHub did not do what it was asked for.
    #[error("GitHub did not answer as expected: {detail}")]
    GitHub { detail: String },
    /// There is no connection, or nothing came back in time. `what` did not work because of that.
    #[error("{what}: {detail}")]
    NoAnswer { what: String, detail: String },
    /// The user interrupted a step of a task. `step` names it.
    #[error("{step} was interrupted by the user")]
    Interrupted { step: String },
    /// The worktree of a task was not removed, because something in it would be lost or is in the
    /// way that only a person can deal with. `text` says what. Trying again changes nothing. Also
    /// that removing it has begun and failed, so that only a person can say what it is worth now.
    ///
    /// Only what Nook has seen for certain is this. A Git that fails or a file that cannot be read
    /// is not, because that can be over in a moment.
    #[error("{text}")]
    Refused { text: String },
    /// Nook could not find out whether what was merged has everything of a task, so it did not close
    /// the task. That can be over when it is tried again.
    #[error(
        "nook cannot tell whether pull request #{number} was merged with everything of the task"
    )]
    MergeUnknown {
        number: u64,
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// The merged pull request had `commit`, and the gates ran later on a branch that a person had moved
    /// back to before it. So Nook does not close the task.
    #[error(
        "pull request #{number} was merged, and it had commit {}, which the task does not have \
         anymore; look at what was merged, and then close the task",
        commit.get(..12).unwrap_or(commit)
    )]
    MergedWithMore { number: u64, commit: String },
    /// The pull request was merged with the last commit of the task, so nothing is pushed.
    #[error(
        "pull request #{number} was merged with the last commit of task {id} already, so there is \
         nothing to push"
    )]
    MergedAlready {
        number: u64,
        id: crate::task::TaskId,
    },
    /// GitHub merges the commit that was queued, so a push would not get into the merge.
    #[error(
        "pull request #{number} is in the merge queue, and GitHub would merge it without a new \
         commit; wait until it has left the queue, or take it out on GitHub"
    )]
    InMergeQueue { number: u64 },
    /// What only people read: `text` says what did not work, or why a request was refused
    /// and what to do about it.
    #[error("{text}")]
    Other {
        text: String,
        source: Option<Box<dyn std::error::Error + Send + Sync>>,
    },
}

impl Error {
    pub fn other(text: impl Into<String>) -> Self {
        Self::Other {
            text: text.into(),
            source: None,
        }
    }

    pub fn refused(text: impl Into<String>) -> Self {
        Self::Refused { text: text.into() }
    }

    /// This error with another `text`. It is still for a person if this one is.
    #[must_use]
    pub fn reworded(&self, text: impl Into<String>) -> Self {
        match self {
            Self::Refused { .. } => Self::refused(text),
            _ => Self::other(text),
        }
    }

    /// `what` did not work because of `source`.
    pub fn failed(
        what: impl Into<String>,
        source: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Self {
        Self::Other {
            text: what.into(),
            source: Some(source.into()),
        }
    }

    /// Whether something did not work only because of the connection, so that it can work later.
    #[must_use]
    pub fn is_no_answer(&self) -> bool {
        match self {
            Self::NoAnswer { .. } => true,
            Self::Other { source, .. } => { source.as_ref() }
                .and_then(|source| source.downcast_ref::<Self>())
                .is_some_and(Self::is_no_answer),
            _ => false,
        }
    }

    /// `git command` could not run, or `detail` is what it said when it failed.
    pub fn git(command: &str, detail: impl fmt::Display) -> Self {
        Self::other(format!("git {command} failed: {detail}"))
    }

    #[must_use]
    pub fn non_utf8_path(path: &Path) -> Self {
        Self::other(format!("the path {} is not valid UTF-8", path.display()))
    }

    #[must_use]
    pub fn daemon_stopping() -> Self {
        Self::other("the daemon is stopping and accepts no new processes")
    }
}

/// The error and each of its sources, joined with ": ".
#[must_use]
pub fn describe(error: &Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

#[cfg(test)]
mod tests;
