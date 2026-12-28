//! When and why a project was stopped and started: `nook project history`.
//!
//! The stops and starts of the project are about no task, so they are no events. A stop that is over
//! is [kept](crate::store) in a table of its own, in the transaction that ends it. When the
//! automatic retries of the project were [stopped](crate::retry_stop) and allowed again follows from
//! the events alone, also for the time before there was this history.

use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::event::unix_millis;
use crate::retry_stop::{FAILURES_IN_A_ROW, RetryStop};
use crate::stop::{Stop, StoppedBy};
use crate::task::TaskId;
use crate::text::{cut, plain};
use crate::timeline::By;

/// The most entries that a client gets, and the most stops and starts that the database keeps. They
/// are the last ones.
pub(crate) const MOST: usize = 200;

/// The most characters of a reason.
const REASON: usize = 500;

/// Every stop and start of a project and of its automatic retries, the oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectHistory {
    /// How many entries were left out, which are older than those that are here.
    pub left_out: usize,
    /// The last entries, at most 200.
    pub entries: Vec<ProjectEntry>,
}

/// One stop or start of a project, or of its automatic retries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectEntry {
    /// When it happened. For one that cannot be read, when it was over.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    pub what: ProjectWhat,
    /// Who did it, if that is known.
    pub by: Option<By>,
    /// Why, on one line, for a person.
    pub reason: Option<String>,
    /// The task whose automatic retry failed last, if the retries were stopped.
    pub task: Option<TaskId>,
}

/// What happened to a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectWhat {
    /// No agent and no gate started from then on.
    Stopped,
    Started,
    /// Nook retried no task by itself from then on.
    RetriesStopped,
    RetriesAllowed,
    /// A stop that cannot be read.
    Unreadable,
}

impl ProjectEntry {
    /// The sign in front of the entry. It is that of something that went wrong if Nook stopped the
    /// project or the retries.
    #[must_use]
    pub fn sign(&self) -> char {
        match self.what {
            ProjectWhat::Stopped if self.by == Some(By::Nook) => '✗',
            ProjectWhat::Stopped => '‖',
            ProjectWhat::RetriesStopped => '✗',
            ProjectWhat::Started | ProjectWhat::RetriesAllowed => '↻',
            ProjectWhat::Unreadable => '?',
        }
    }

    /// What a person reads after the sign, at most ten characters.
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self.what {
            ProjectWhat::Stopped => "stopped",
            ProjectWhat::Started => "started",
            ProjectWhat::RetriesStopped | ProjectWhat::RetriesAllowed => "retries",
            ProjectWhat::Unreadable => "unreadable",
        }
    }

    pub(crate) fn stopped(stop: &Stop) -> Self {
        let (by, who) = match stop.by {
            StoppedBy::User => (By::User, "by you"),
            StoppedBy::Nook => (By::Nook, "by Nook"),
        };
        let reason = match &stop.reason {
            Some(reason) => format!("{who}: {reason}"),
            None => who.to_owned(),
        };
        Self::new(stop.at, ProjectWhat::Stopped, Some(by), &reason)
    }

    /// Only a person starts a project.
    pub(crate) fn started(at: SystemTime) -> Self {
        Self::new(at, ProjectWhat::Started, Some(By::User), "by you")
    }

    /// A stop that was over `at` this time and cannot be read because of `why`.
    pub(crate) fn unreadable(at: SystemTime, why: &str) -> Self {
        let reason = format!("a stop of the project: {why}");
        Self::new(at, ProjectWhat::Unreadable, None, &reason)
    }

    fn retries_stopped(stop: RetryStop) -> Self {
        let RetryStop { task, at } = stop;
        let reason = format!(
            "stopped by Nook: {FAILURES_IN_A_ROW} failed in a row, the last one in task {task}"
        );
        Self {
            task: Some(task),
            ..Self::new(at, ProjectWhat::RetriesStopped, Some(By::Nook), &reason)
        }
    }

    fn retries_allowed(at: SystemTime) -> Self {
        let what = ProjectWhat::RetriesAllowed;
        Self::new(at, what, Some(By::User), "allowed again by you")
    }

    fn new(at: SystemTime, what: ProjectWhat, by: Option<By>, reason: &str) -> Self {
        let words = plain(reason);
        let mut reason = words.split_whitespace().collect::<Vec<_>>().join(" ");
        cut(&mut reason, REASON);
        Self {
            at,
            what,
            by,
            reason: Some(reason),
            task: None,
        }
    }
}

/// When the automatic retries of a project were stopped and allowed again, as its events say.
#[derive(Debug, Clone, Default)]
pub(crate) struct RetryStops(Vec<ProjectEntry>);

impl RetryStops {
    /// Takes in that the stop was `before` an event and is `after` it, which was recorded `at` this
    /// time.
    pub(crate) fn take(
        &mut self,
        before: Option<RetryStop>,
        after: Option<RetryStop>,
        at: SystemTime,
    ) {
        match (before, after) {
            (None, Some(stop)) => self.0.push(ProjectEntry::retries_stopped(stop)),
            (Some(_), None) => self.0.push(ProjectEntry::retries_allowed(at)),
            _ => {}
        }
    }
}

impl ProjectHistory {
    /// The last of the `stops` and starts of the project, of which `dropped` older ones are not
    /// kept, and of what happened to its retries.
    pub(crate) fn of(dropped: usize, stops: Vec<ProjectEntry>, retries: RetryStops) -> Self {
        let mut entries = by_time(stops, retries.0);
        let too_many = entries.len().saturating_sub(MOST);
        Self {
            left_out: dropped + too_many,
            entries: entries.split_off(too_many),
        }
    }
}

/// Both lists as one, by time. Each keeps its order, also if the clock was set back.
fn by_time(one: Vec<ProjectEntry>, other: Vec<ProjectEntry>) -> Vec<ProjectEntry> {
    let mut all = Vec::with_capacity(one.len() + other.len());
    let mut other = other.into_iter().peekable();
    for entry in one {
        while let Some(earlier) = other.next_if(|it| it.at < entry.at) {
            all.push(earlier);
        }
        all.push(entry);
    }
    all.extend(other);
    all
}

#[cfg(test)]
mod tests;
