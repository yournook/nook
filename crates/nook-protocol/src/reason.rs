//! The reasons for which a task needs a person: which of them a person has looked at, and what to
//! do next. Every client goes by this, so that all of them show the same.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::cause::{Cause, CauseKind};
use crate::event::Signal;
use crate::pull_request::{PullRequestCheckOutcome, PullRequestStatus, ReviewVerdict};
use crate::status::TaskDetails;
use crate::task::Task;

pub mod event;
mod special;
pub mod thing;

/// More reasons of one run than this are not remembered as seen.
const MOST: usize = 1000;

/// A reason is remembered by everything that was said about it, so one with another result is
/// another one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ReasonId(String);

impl ReasonId {
    #[must_use]
    pub fn of_signal(signal: &Signal) -> Self {
        Self::of(&("signal", signal))
    }

    /// Of a [cause](TaskDetails::task) that is not about the signals. The next jobs and reviews on
    /// GitHub can fail or say the same again, so it is about those of now.
    #[must_use]
    pub fn of_cause(details: &TaskDetails, cause: &Cause) -> Self {
        let status = details.pull_request_status.as_ref();
        let sources = status.map(|status| sources(cause.kind, status));
        Self::of(&("cause", cause.kind, &cause.detail, sources))
    }

    fn of(parts: &impl Serialize) -> Self {
        let said = serde_json::to_vec(parts).unwrap_or_default();
        let hash = Sha256::digest(said);
        let mut id = String::new();
        for byte in hash.iter().take(8) {
            let _ = write!(id, "{byte:02x}");
        }
        Self(id)
    }
}

fn sources(kind: CauseKind, status: &PullRequestStatus) -> Vec<String> {
    match kind {
        CauseKind::CiFailed => {
            let failed = { status.checks.iter() }
                .filter(|check| check.outcome == PullRequestCheckOutcome::Failed);
            failed
                .map(|check| format!("{:?} {:?}", check.job, check.url))
                .collect()
        }
        CauseKind::ChangesRequested => {
            let asks = { status.reviews.iter() }
                .filter(|review| review.verdict == ReviewVerdict::ChangesRequested);
            asks.map(|review| review.id.clone()).collect()
        }
        _ => Vec::new(),
    }
}

impl Task {
    /// Whether a person has looked at the reason in this run of the task.
    #[must_use]
    pub fn was_seen(&self, reason: &ReasonId) -> bool {
        self.seen_reasons.contains(reason)
    }

    /// Those of the `reasons` that are to be recorded as seen.
    #[must_use]
    pub fn not_seen(&self, reasons: Vec<ReasonId>) -> Vec<ReasonId> {
        let room = MOST.saturating_sub(self.seen_reasons.len());
        let new = reasons.into_iter().filter(|it| !self.was_seen(it));
        new.take(room).collect()
    }
}

/// The one button that stands out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandsOut {
    /// The person wrote this many notes on the lines that they look at, so they want changes.
    Reject { notes: usize },
    /// To the [thing](thing::things) with this place, which was not seen.
    Next { thing: usize },
    /// What helps, see [`NeedsYou::actions`](crate::cause::NeedsYou::actions).
    GoOn,
}

impl StandsOut {
    /// `seen` is whether each thing was seen, with all of its reasons, and `current` the one that is
    /// shown.
    #[must_use]
    pub fn of(new_notes: usize, can_reject: bool, seen: &[bool], current: Option<usize>) -> Self {
        if new_notes > 0 && can_reject {
            return Self::Reject { notes: new_notes };
        }
        next_unseen(seen, current).map_or(Self::GoOn, |thing| Self::Next { thing })
    }
}

/// The first one after `current` that was not seen, and around the end.
#[must_use]
pub fn next_unseen(seen: &[bool], current: Option<usize>) -> Option<usize> {
    let start = current.map_or(0, |at| at + 1);
    let all = (0..seen.len()).map(|after| (start + after) % seen.len());
    { all.filter(|&at| Some(at) != current) }.find(|&at| !seen[at])
}

#[cfg(test)]
mod tests;
