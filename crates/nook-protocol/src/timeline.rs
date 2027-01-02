//! What `nook task history` shows.

use std::time::SystemTime;

use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::event::{StateChanged, unix_millis};
use crate::task::Task;

/// What the recorded reason of each stop by the user says, after the step that ran.
pub const BY_USER: &str = "interrupted by the user";

/// How the recorded reason of an end at the limit of the plan begins.
pub const AT_LIMIT: &str = "usage limit";

/// The oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timeline {
    pub stops: u32,
    /// They are older than those that are here.
    pub left_out: usize,
    /// The last entries, at most 200.
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    pub run: u32,
    pub what: What,
    pub by: Option<By>,
    /// On one line, for a person.
    pub reason: Option<String>,
    /// Only what is new, on one line. `None` if there is nothing, or if no agent got it.
    pub told: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    /// Something went wrong.
    Stopped,
    /// Nothing went wrong: it was the limit of the plan, or the user.
    Paused,
    /// It can be a stop, a start, or a detail.
    Unreadable,
    Retried,
    WentOn,
    Fixing,
    /// The agent solved the conflict with the base branch before the gates.
    Solved,
    /// A person has to solve it.
    NotSolved,
    Talked,
    Rechecked,
    /// The checks run again with newer changes of the tasks that it needs.
    Updated,
    /// The agent could not go on in its conversation, and began a new one in the same run.
    BeganAnew,
    /// The run changed nothing.
    AsBefore,
    /// The changes of the tasks that it needs conflict.
    Waits,
    GatesPassed,
    /// A person has to look at it, and not because every gate passed.
    ToReview,
    Approved,
    Rejected,
    /// Nook could not start it when that was due, or its agent did not start and only its checks run.
    NoStart,
    /// Nook does not resume it after the limit.
    NoResume,
    Merged,
    Dropped,
    Cleaned,
    /// Something changed in the worktree while Nook closed the task, and a commit has that.
    Kept,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    User,
    Nook,
}

impl What {
    #[must_use]
    pub fn sign(self) -> char {
        match self {
            Self::Stopped | Self::Rejected | Self::NoStart | Self::Dropped => '✗',
            Self::Paused | Self::Waits | Self::NoResume => '‖',
            Self::Unreadable => '?',
            Self::Retried
            | Self::WentOn
            | Self::Fixing
            | Self::Talked
            | Self::Rechecked
            | Self::Updated
            | Self::BeganAnew => '↻',
            Self::AsBefore => '=',
            Self::Kept => '+',
            Self::ToReview | Self::NotSolved => '!',
            Self::Solved | Self::GatesPassed | Self::Approved | Self::Merged | Self::Cleaned => '✓',
        }
    }

    /// Only [`What::GatesPassed`], which has no reason, is longer than ten characters.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Stopped | Self::Paused => say!("stopped", as "of the history"),
            Self::Unreadable => say!("unreadable", as "of the history"),
            Self::Retried => say!("retried", as "of the history"),
            Self::WentOn => say!("went on", as "of the history"),
            Self::Fixing => say!("fixing", as "of the history"),
            Self::Solved => say!("solved", as "of the history"),
            Self::NotSolved => say!("not solved", as "of the history"),
            Self::Talked => say!("talked", as "of the history"),
            Self::Rechecked => say!("rechecked", as "of the history"),
            Self::Updated => say!("updated", as "of the history"),
            Self::BeganAnew => say!("began anew", as "of the history"),
            Self::AsBefore => say!("as before", as "of the history"),
            Self::Waits => say!("waits", as "of the history"),
            Self::GatesPassed => say!("gates passed", as "of the history"),
            Self::ToReview => say!("to review", as "of the history"),
            Self::Approved => say!("approved", as "of the history"),
            Self::Rejected => say!("rejected", as "of the history"),
            Self::NoStart => say!("no start", as "of the history"),
            Self::NoResume => say!("no resume", as "of the history"),
            Self::Merged => say!("merged", as "of the history"),
            Self::Dropped => say!("dropped", as "of the history"),
            Self::Cleaned => say!("cleaned", as "of the history"),
            Self::Kept => say!("kept", as "of the history"),
        }
    }

    #[must_use]
    pub fn is_stop(self) -> bool {
        matches!(self, Self::Stopped | Self::Paused)
    }
}

pub type Said = (What, Option<By>, Option<String>);

/// The run ended without a verdict of a person, and the task is then as `after` says. `gates` are
/// those that failed it.
pub fn stopped(after: &Task, change: &StateChanged, gates: Option<String>) -> Said {
    let own_end = change.end_before_stop();
    if change.interrupted && own_end.is_none() {
        // What follows is worth a look, such as a process that could not be ended.
        let rest = change.reason.split_once(BY_USER).map(|(_, rest)| rest);
        if let Some(gates) = gates {
            let rest = rest.unwrap_or_default();
            return (
                What::Stopped,
                None,
                Some(format!("{gates}, and you stopped it{rest}")),
            );
        }
        let reason = match rest {
            Some(rest) => format!("by you{rest}"),
            None => format!("by you: {}", change.reason),
        };
        return (What::Paused, Some(By::User), Some(reason));
    }
    let and = own_end.as_ref().map_or("", |_| ", and you stopped it");
    let ended = own_end.as_deref().unwrap_or(&change.reason);
    let (what, ended) = if change.usage_limit.is_some() {
        // Without a step, Nook does not wait for the end of the limit, and the rest says why.
        let rest = { change.limit_step.is_none() }.then(|| match ended.strip_prefix(AT_LIMIT) {
            Some(rest) => rest.to_owned(),
            None => format!("; {ended}"),
        });
        let rest = rest.unwrap_or_default();
        (What::Paused, format!("limit of the plan{rest}"))
    } else {
        (What::Stopped, gates.unwrap_or_else(|| ended.to_owned()))
    };
    let never = after.no_resume();
    let never = never.map_or_else(String::new, |never| format!(", {never}"));
    (what, None, Some(format!("{ended}{and}{never}")))
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{By, Entry, Timeline, What};
    use std::time::{Duration, UNIX_EPOCH};

    #[must_use]
    pub fn sample_timeline() -> Timeline {
        let at = |seconds: u64| UNIX_EPOCH + Duration::from_secs(1_700_000_000 + seconds);
        Timeline {
            stops: 3,
            left_out: 2,
            entries: vec![
                Entry {
                    at: at(0),
                    run: 1,
                    what: What::Stopped,
                    by: None,
                    reason: Some("test: exit code 101".to_owned()),
                    told: None,
                },
                Entry {
                    at: at(60),
                    run: 2,
                    what: What::Retried,
                    by: Some(By::Nook),
                    reason: Some("by itself, 1 of 2".to_owned()),
                    told: Some("the log of the gate".to_owned()),
                },
                Entry {
                    at: at(120),
                    run: 2,
                    what: What::GatesPassed,
                    by: None,
                    reason: None,
                    told: None,
                },
                Entry {
                    at: at(180),
                    run: 3,
                    what: What::Updated,
                    by: Some(By::User),
                    reason: Some("by you: task 6 changed".to_owned()),
                    told: None,
                },
            ],
        }
    }
}

#[cfg(test)]
mod tests;
