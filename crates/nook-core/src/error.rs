//! Error type shared across nook.
//!
//! The errors of a feature are an enum of their own next to its code, and [`Error`]
//! has one line for it. Only what several features report or look for is a variant
//! here.

use std::error::Error as _;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::ExitStatus;

/// An error that nook reports to the user.
///
/// A variant without a message of its own has that of the error in it, and the same
/// sources.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub enum Error {
    PullRequest(#[from] crate::pull_request::PullRequestError),

    /// Anything that only people read: `text` says what did not work, or why a request
    /// was refused and what to do about it.
    #[error("{text}")]
    Other {
        text: String,
        source: Option<Box<dyn std::error::Error + Send + Sync>>,
    },
    #[error("no project named \"{name}\" is registered")]
    ProjectNotFound {
        name: String,
    },
    #[error(
        "the repository {} is not registered with nook; run `nook init` in it, or \
         `nook project relocate <project>` if it is the repository of a project and was moved",
        repository.display()
    )]
    ProjectNotRegistered {
        repository: PathBuf,
    },
    #[error("a nook daemon is already running for {}", dir.display())]
    DaemonAlreadyRunning {
        dir: PathBuf,
    },
    #[error("no task {id}")]
    TaskNotFound {
        id: crate::task::TaskId,
    },
    #[error(
        "the local branch {branch:?} does not exist in this repository; if it is the \
         worktree.base of nook.toml or ~/.nook/nook.toml, change it there"
    )]
    BranchNotFound {
        branch: String,
    },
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
    /// The home directory of the current user could not be determined.
    #[error("could not find the home directory; set HOME to an absolute path")]
    HomeDirNotFound,
    /// The lock file of a project could not be created or locked.
    #[error("could not lock {}", path.display())]
    ProjectLock {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The daemon is shutting down, so it starts no new process.
    #[error("the daemon is stopping and accepts no new processes")]
    DaemonStopping,
    /// A git command could not be run or exited with an unexpected failure.
    #[error("git {command} failed: {detail}")]
    Git {
        command: String,
        detail: String,
    },
    /// The path cannot be stored because it is not valid UTF-8.
    #[error("the path {} is not valid UTF-8", path.display())]
    NonUtf8Path {
        path: PathBuf,
    },
    /// The repository has no remote to push to.
    #[error(
        "the repository has no remote \"origin\" to push to; add one with `git remote add origin <url>`"
    )]
    NoRemote,
    /// A push would go to more than one repository.
    #[error("the remote \"origin\" has several push URLs, and Nook pushes to one repository only")]
    SeveralPushUrls,
    /// The remote is not a repository on GitHub.
    #[error("the remote \"origin\" is not on github.com, so there is no pull request: {url}")]
    NotOnGitHub {
        url: String,
    },
    /// Nook asks GitHub with the GitHub CLI.
    #[error(
        "the GitHub CLI `gh` was not found; install it from https://cli.github.com and run `gh auth login`"
    )]
    GitHubCliMissing,
    /// The GitHub CLI has no login.
    #[error("you are not logged in to GitHub; run `gh auth login`")]
    GitHubLoginMissing,
    /// GitHub does not tell whether the repository is missing or hidden.
    #[error(
        "GitHub has no repository {repository} that your login can see; `gh auth status` shows the login"
    )]
    NoAccessToRepository {
        repository: String,
    },
    /// GitHub did not do what it was asked for.
    #[error("GitHub did not answer as expected: {detail}")]
    GitHub {
        detail: String,
    },
    /// The user interrupted a step of a task. `step` names it.
    #[error("{step} was interrupted by the user")]
    Interrupted {
        step: String,
    },
    /// A file that Nook reads or writes for git could not be used.
    #[error("could not use {}: {detail}", path.display())]
    GitFile {
        path: PathBuf,
        detail: String,
    },
}

impl Error {
    pub(crate) fn other(text: impl Into<String>) -> Self {
        Self::Other {
            text: text.into(),
            source: None,
        }
    }

    /// `what` did not work because of `source`.
    pub(crate) fn failed(
        what: impl Into<String>,
        source: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Self {
        Self::Other {
            text: what.into(),
            source: Some(source.into()),
        }
    }
}

/// The error and each of its sources, joined with ": ".
pub(crate) fn describe(error: &Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

pub(crate) fn describe_exit(status: ExitStatus) -> String {
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("exited with code {code}"),
        (None, Some(signal)) => format!("was killed by signal {signal}"),
        (None, None) => "did not succeed".to_owned(),
    }
}

/// How a check ended that has this recorded exit code.
pub(crate) fn describe_exit_code(code: Option<i32>) -> String {
    code.map_or_else(
        || "was killed".to_owned(),
        |code| format!("exited with code {code}"),
    )
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;
    use std::io;

    use super::{Error, describe};
    use crate::pull_request::PullRequestError;

    #[test]
    fn the_error_of_a_feature_adds_nothing_to_the_message_or_the_chain() {
        let error = Error::failed(
            "could not lock /n/daemon.lock",
            io::Error::other("the disk is full"),
        );
        assert_eq!(error.to_string(), "could not lock /n/daemon.lock");
        let source = error.source().unwrap();
        assert!(source.is::<io::Error>(), "{source:?}");
        assert!(source.source().is_none());

        let nested = Error::from(PullRequestError::PullRequestNotOpened {
            branch: "nook/1".to_owned(),
            source: Box::new(error),
        });
        assert_eq!(
            describe(&nested),
            "nook/1 was pushed, but no pull request was opened; try again to open it: \
             could not lock /n/daemon.lock: the disk is full"
        );
    }
}
