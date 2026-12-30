//! When and why a task stopped and started again: `nook task history`.

use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::event::{StateChanged, unix_millis};
use crate::task::Task;

/// What the recorded reason of each stop by the user says, after the step that ran.
pub const BY_USER: &str = "interrupted by the user";

/// How the recorded reason of an end at the limit of the plan begins.
pub const AT_LIMIT: &str = "usage limit";

/// Every stop and start of a task, the oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timeline {
    /// How many times the task stopped, also those that were left out.
    pub stops: u32,
    /// How many entries were left out, which are older than those that are here.
    pub left_out: usize,
    /// The last entries, at most 200.
    pub entries: Vec<Entry>,
}

/// One stop or start of a task, or what decided about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// When it was recorded.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// The run of the task that it belongs to, from 1. A start begins a new one.
    pub run: u32,
    /// What happened.
    pub what: What,
    /// Who did it, if that is known.
    pub by: Option<By>,
    /// Why, on one line, for a person.
    pub reason: Option<String>,
    /// What the agent was told that is new, on one line. `None` if there is nothing, or if no agent
    /// got it.
    pub told: Option<String>,
}

/// What happened to a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    /// It stopped because something went wrong.
    Stopped,
    /// It stopped although nothing went wrong: at the limit of the plan, or because of the user.
    Paused,
    /// Something was recorded that cannot be read. It can be a stop, a start, or a detail.
    Unreadable,
    /// An agent works on it again.
    Retried,
    /// The agent goes on where it was.
    WentOn,
    /// The agent is to fix what is wrong.
    Fixing,
    /// The agent solved the conflict with the base branch that Nook asked it about before the gates.
    Solved,
    /// It did not, so a person has to.
    NotSolved,
    /// The user talks to the agent.
    Talked,
    /// The checks alone run again.
    Rechecked,
    /// The checks run again with newer changes of the tasks that it needs.
    Updated,
    /// The agent could not go on in its conversation, and began a new one in the same run.
    BeganAnew,
    /// The run changed nothing, so the task is what it was before.
    AsBefore,
    /// It waits for other tasks, whose changes conflict.
    Waits,
    /// Every gate passed.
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
}

/// Who did something to a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// The user of Nook.
    User,
    /// Nook, by itself.
    Nook,
}

impl What {
    /// The sign in front of the entry.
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
            Self::ToReview | Self::NotSolved => '!',
            Self::Solved | Self::GatesPassed | Self::Approved | Self::Merged | Self::Cleaned => '✓',
        }
    }

    /// What a person reads after the sign. Only [`What::GatesPassed`], which has no reason, is longer
    /// than ten characters.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Stopped | Self::Paused => "stopped",
            Self::Unreadable => "unreadable",
            Self::Retried => "retried",
            Self::WentOn => "went on",
            Self::Fixing => "fixing",
            Self::Solved => "solved",
            Self::NotSolved => "not solved",
            Self::Talked => "talked",
            Self::Rechecked => "rechecked",
            Self::Updated => "updated",
            Self::BeganAnew => "began anew",
            Self::AsBefore => "as before",
            Self::Waits => "waits",
            Self::GatesPassed => "gates passed",
            Self::ToReview => "to review",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::NoStart => "no start",
            Self::NoResume => "no resume",
            Self::Merged => "merged",
            Self::Dropped => "dropped",
            Self::Cleaned => "cleaned",
        }
    }

    /// Whether the task stopped with it, so that it counts for [`Timeline::stops`].
    #[must_use]
    pub fn is_stop(self) -> bool {
        matches!(self, Self::Stopped | Self::Paused)
    }
}

/// What an entry says: what happened, who did it, and why.
pub type Said = (What, Option<By>, Option<String>);

/// How `change` ended a run without a verdict of a person, after which the task is as `after` says.
/// `gates` are those that failed it, if some did.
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
