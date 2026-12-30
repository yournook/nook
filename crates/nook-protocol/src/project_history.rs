//! When and why a project was stopped and started: `nook project history`.
//!
//! The stops and starts of the project are about no task, so they are no events. A stop that is over
//! is kept in a table of its own, in the transaction that ends it.

use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::event::unix_millis;
use crate::stop::{Stop, StoppedBy};
use crate::text::{cut, plain};
use crate::timeline::By;

/// The most entries that a client gets, and the most stops and starts that the database keeps. They
/// are the last ones.
pub const MOST: usize = 200;

/// The most characters of a reason.
pub const REASON: usize = 500;

/// Every stop and start of a project, the oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectHistory {
    /// How many entries were left out, which are older than those that are here.
    pub left_out: usize,
    /// The last entries, at most 200.
    pub entries: Vec<ProjectEntry>,
}

/// One stop or start of a project.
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
}

/// What happened to a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectWhat {
    /// No agent and no gate started from then on.
    Stopped,
    Started,
    /// A stop that cannot be read.
    Unreadable,
}

impl ProjectEntry {
    /// The sign in front of the entry. It is that of something that went wrong if Nook stopped the
    /// project.
    #[must_use]
    pub fn sign(&self) -> char {
        match self.what {
            ProjectWhat::Stopped if self.by == Some(By::Nook) => '✗',
            ProjectWhat::Stopped => '‖',
            ProjectWhat::Started => '↻',
            ProjectWhat::Unreadable => '?',
        }
    }

    /// What a person reads after the sign, at most ten characters.
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self.what {
            ProjectWhat::Stopped => "stopped",
            ProjectWhat::Started => "started",
            ProjectWhat::Unreadable => "unreadable",
        }
    }

    #[must_use]
    pub fn stopped(stop: &Stop) -> Self {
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
    #[must_use]
    pub fn started(at: SystemTime) -> Self {
        Self::new(at, ProjectWhat::Started, Some(By::User), "by you")
    }

    /// A stop that was over `at` this time and cannot be read because of `why`.
    #[must_use]
    pub fn unreadable(at: SystemTime, why: &str) -> Self {
        let reason = format!("a stop of the project: {why}");
        Self::new(at, ProjectWhat::Unreadable, None, &reason)
    }

    #[must_use]
    pub fn new(at: SystemTime, what: ProjectWhat, by: Option<By>, reason: &str) -> Self {
        let words = plain(reason);
        let mut reason = words.split_whitespace().collect::<Vec<_>>().join(" ");
        cut(&mut reason, REASON);
        Self {
            at,
            what,
            by,
            reason: Some(reason),
        }
    }
}

impl ProjectHistory {
    /// The last of `entries`, which are the stops and starts of the project, and of which `dropped`
    /// older ones are not kept.
    #[must_use]
    pub fn of(dropped: usize, mut entries: Vec<ProjectEntry>) -> Self {
        let too_many = entries.len().saturating_sub(MOST);
        Self {
            left_out: dropped + too_many,
            entries: entries.split_off(too_many),
        }
    }
}

#[cfg(test)]
mod tests;
