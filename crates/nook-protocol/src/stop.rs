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
pub enum GatesChange {
    /// Everything that is not as before. A person who starts the project again agrees to exactly
    /// this.
    Changed(Vec<Difference>),
    /// What was before could not be read, so this is everything that counts now.
    UnknownBefore {
        /// The default branch.
        branch: String,
        /// The commit whose `nook.toml` counts now.
        commit: String,
        /// The address of `origin`.
        address: String,
        /// The names of the Git settings that decide whom nook asks.
        settings: Vec<String>,
    },
}

/// `was` is what counted before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Difference {
    /// The address of `origin`.
    Address {
        was: String,
        is: String,
    },
    /// The names of other Git settings, such as the program with which Git reaches GitHub.
    Settings(Vec<String>),
    DefaultBranch {
        was: String,
        is: String,
    },
    /// The `nook.toml` says something else. The commits are those that it is from.
    NookToml {
        /// The default branch.
        branch: String,
        was: String,
        is: String,
        why: WhyChanged,
    },
}

/// What is known of the `nook.toml` that counts now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhyChanged {
    /// GitHub does not have it.
    Own,
    /// GitHub has the commit, and newer ones with another `nook.toml`.
    Older,
    /// GitHub did not say whether it has it.
    NoAnswer,
    /// `origin` is elsewhere, or there is none.
    NotOnGitHub,
    /// The branch here did not move. The `nook.toml` of GitHub counted before, for example until
    /// somebody rewrote the branch there.
    CountsAgain,
    /// It is the one of GitHub, but GitHub does not have the one that counted before.
    OwnIsGone,
    /// It is the one of GitHub, as the one before was. This alone stops nothing.
    AsOnGitHub,
}

impl fmt::Display for GatesChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sentences = match self {
            Self::Changed(differences) => {
                let changed = say!(
                    "what decides the gates of the next task changed while an agent or a lead \
                     worked"
                );
                let changed = [changed.to_owned()].into_iter();
                let differences = differences.iter().map(Difference::to_string);
                changed.chain(differences).collect()
            }
            Self::UnknownBefore {
                branch,
                commit,
                address,
                settings,
            } => {
                let mut sentences = vec![
                    say!(
                        "nook could not read what decided the gates of the next task before an \
                         agent or a lead worked"
                    )
                    .to_owned(),
                    say!(
                        "the nook.toml of commit {commit} in the branch {branch} counts now",
                        commit,
                        branch
                    ),
                    say!("the address of origin is {address}", address),
                ];
                if !settings.is_empty() {
                    sentences.push(say!(
                        "these Git settings of the repository decide how nook reaches GitHub: \
                         {names}",
                        names = settings.join(", ")
                    ));
                }
                sentences
            }
        };
        f.write_str(&sentences.join("; "))
    }
}

impl fmt::Display for Difference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&match self {
            Self::Address { was, is } => {
                say!("the address of origin changed from {was} to {is}", was, is)
            }
            Self::Settings(names) => say!(
                "the Git settings of the repository that decide how nook reaches GitHub changed: \
                 {names}",
                names = names.join(", ")
            ),
            Self::DefaultBranch { was, is } => {
                say!(
                    "the default branch here changed from {was} to {is}",
                    was,
                    is
                )
            }
            Self::NookToml {
                branch,
                was,
                is,
                why,
            } => match why {
                WhyChanged::Own => say!(
                    "the nook.toml of commit {is} in the branch {branch} here counts instead of \
                     that of commit {was}, and GitHub does not have that change",
                    is,
                    branch,
                    was
                ),
                WhyChanged::Older => say!(
                    "the nook.toml of commit {is} in the branch {branch} here counts instead of \
                     that of commit {was}, and GitHub has a newer one",
                    is,
                    branch,
                    was
                ),
                WhyChanged::NoAnswer => say!(
                    "the nook.toml of commit {is} in the branch {branch} here counts instead of \
                     that of commit {was}, and GitHub did not say whether it has that change",
                    is,
                    branch,
                    was
                ),
                WhyChanged::NotOnGitHub => say!(
                    "the nook.toml of commit {is} in the branch {branch} here counts instead of \
                     that of commit {was}, and nook cannot look for that change on GitHub, \
                     because origin is not there",
                    is,
                    branch,
                    was
                ),
                WhyChanged::CountsAgain => say!(
                    "the nook.toml of commit {is} in the branch {branch} here counts instead of \
                     that of GitHub in commit {was}, although the branch here did not move",
                    is,
                    branch,
                    was
                ),
                WhyChanged::OwnIsGone => say!(
                    "the nook.toml of commit {is} counts, as GitHub has it, instead of that of \
                     commit {was}, which GitHub does not have",
                    is,
                    was
                ),
                WhyChanged::AsOnGitHub => say!(
                    "the nook.toml of commit {is} counts instead of that of commit {was}, as on \
                     GitHub",
                    is,
                    was
                ),
            },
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
