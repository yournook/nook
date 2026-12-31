//! No agent tells Nook that it is done or asks for a permission. But one that works keeps its
//! screen moving, and one that waits leaves it as it is.
//!
//! [`Waiting`] is slower and more careful than [`Turn`], because the user is notified of it. It
//! also needs a reason to believe that silence means something.

use std::time::{Duration, SystemTime};

pub use nook_protocol::turn::*;

const WAITS_AFTER: Duration = Duration::from_secs(10);

const WORKS_AFTER: Duration = Duration::from_secs(2);

/// For a user who does not look at the screen of the agent.
#[derive(Debug, Clone)]
pub(crate) struct Waiting {
    turn: Turn,
    /// An agent that was given nothing to do can only wait.
    has_work: bool,
    /// `None` if the screen has rested since it moved.
    moves_since: Option<SystemTime>,
    has_moved: bool,
    /// A short movement while the agent waits does not count as work.
    worked_at: SystemTime,
}

impl Waiting {
    pub(crate) fn new(now: SystemTime, has_work: bool) -> Self {
        Self {
            turn: Turn::new(now),
            has_work,
            moves_since: None,
            has_moved: false,
            worked_at: now,
        }
    }

    /// False if nobody can know whether the agent waits.
    pub(crate) fn waits(&self, now: SystemTime) -> bool {
        let is_known = self.has_moved || !self.has_work;
        is_known && !is_within(Some(self.worked_at), WAITS_AFTER, now)
    }

    pub(crate) fn stirred(&mut self, now: SystemTime) {
        self.turn.stirred(now);
    }

    /// `is_message` is whether that gave the agent something to do.
    pub(crate) fn told(&mut self, now: SystemTime, is_message: bool) {
        self.turn.told(now);
        self.moves_since = None;
        self.worked_at = now;
        self.has_work |= is_message;
    }

    /// If the agent is quiet from now on, it waits, also if it never showed how it looks while it
    /// works.
    pub(crate) fn broken_off(&mut self, now: SystemTime) {
        self.turn.stirred(now);
        self.has_work = false;
    }

    pub(crate) fn printed(&mut self, now: SystemTime) -> bool {
        let waited = self.waits(now);
        if !self.turn.works(now) {
            self.moves_since = None;
        }
        if !self.turn.printed(now) {
            return false;
        }
        let since = *self.moves_since.get_or_insert(now);
        let is_moving = !is_within(Some(since), WORKS_AFTER, now);
        self.has_moved |= is_moving;
        if is_moving || !waited {
            self.worked_at = now;
        }
        is_moving
    }
}

#[cfg(test)]
mod tests;
