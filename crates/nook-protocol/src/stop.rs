//! No agent and no gate starts in a stopped project until a person starts it again.

use std::fmt;
use std::time::SystemTime;

use nook_words::{said_by_daemon, say};
use serde::{Deserialize, Serialize};

use crate::event::{Event, unix_millis};
use crate::task::TaskState;

/// It is the end of a sentence about the stop.
pub const HOW_TO_START: &str = "`nook project start` starts it again";

/// What decides the gates of the next task has changed while somebody was at work who must not
/// change it. So nook has stopped the project, and this is the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatesChange {
    /// The default branch.
    pub branch: String,
    /// The commit whose `nook.toml` counts now. A person who starts the project again agrees to
    /// this one only.
    pub commit: String,
    pub why: WhyChanged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhyChanged {
    /// GitHub does not have the `nook.toml`.
    Own,
    /// GitHub has the commit, and newer ones with another `nook.toml`.
    Older,
    /// GitHub did not say whether it has the `nook.toml`.
    NoAnswer,
    /// `origin` is elsewhere, or there is none.
    NotOnGitHub,
    /// The branch here did not move. The `nook.toml` of GitHub counted before, for example until
    /// somebody rewrote the branch there.
    CountsAgain,
    DefaultBranch {
        was: String,
    },
    /// The address of `origin`.
    Address {
        was: String,
        is: String,
    },
    /// Another Git setting, such as the program with which Git reaches GitHub.
    WhomNookAsks,
}

impl fmt::Display for GatesChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { branch, commit, .. } = self;
        f.write_str(&match &self.why {
            WhyChanged::Own => say!(
                "while an agent or a lead worked, the nook.toml in the branch {branch} here \
                 changed with commit {commit}, and GitHub does not have that change",
                branch,
                commit
            ),
            WhyChanged::Older => say!(
                "while an agent or a lead worked, the nook.toml in the branch {branch} here \
                 changed to that of commit {commit}, and GitHub has a newer one",
                branch,
                commit
            ),
            WhyChanged::NoAnswer => say!(
                "while an agent or a lead worked, the nook.toml in the branch {branch} here \
                 changed with commit {commit}, and GitHub did not say whether it has that change",
                branch,
                commit
            ),
            WhyChanged::NotOnGitHub => say!(
                "while an agent or a lead worked, the nook.toml in the branch {branch} here \
                 changed with commit {commit}, and nook cannot look for that change on GitHub, \
                 because origin is not there",
                branch,
                commit
            ),
            WhyChanged::CountsAgain => say!(
                "while an agent or a lead worked, the nook.toml of GitHub stopped counting, and \
                 the one of commit {commit} in the branch {branch} here counts now, although that \
                 branch did not move",
                branch,
                commit
            ),
            WhyChanged::DefaultBranch { was } => say!(
                "while an agent or a lead worked, the default branch here changed from {was} to \
                 {branch}, and the nook.toml of commit {commit} there counts now",
                branch,
                commit,
                was
            ),
            WhyChanged::Address { was, is } => say!(
                "while an agent or a lead worked, the address of origin changed from {was} to \
                 {is}, so another repository would say which nook.toml counts",
                was,
                is
            ),
            WhyChanged::WhomNookAsks => say!(
                "while an agent or a lead worked, a Git setting of the repository changed that \
                 decides how nook reaches GitHub, so somebody else could answer for it"
            )
            .to_owned(),
        })
    }
}

/// As text, it is one sentence without its end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stop {
    pub by: StoppedBy,
    /// One line. A stop by Nook always has one.
    pub reason: Option<String>,
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoppedBy {
    User,
    Nook,
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.by {
            StoppedBy::User => say!("the project is stopped"),
            StoppedBy::Nook => say!("nook stopped the project"),
        })?;
        match &self.reason {
            Some(reason) if self.by == StoppedBy::Nook => {
                write!(f, ": {}", said_by_daemon(reason))
            }
            Some(reason) => write!(f, ": {reason}"),
            None => Ok(()),
        }
    }
}

/// An agent that ended leaves its changes to be committed, so its task still gets to Verifying,
/// where each gate waits. The gates that a restarted daemon is to run again wait there too.
#[must_use]
pub fn lets_start(event: &Event) -> bool {
    match event {
        Event::TaskCreated(created) => created.state.is_active(),
        Event::StateChanged(change) => match change.to {
            TaskState::Preparing | TaskState::Running => true,
            TaskState::Verifying => {
                !matches!(change.from, TaskState::Running | TaskState::Verifying)
            }
            _ => false,
        },
        Event::CheckStarted(_) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests;
