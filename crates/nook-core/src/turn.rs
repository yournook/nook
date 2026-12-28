//! Whose turn it is in a conversation with an agent.
//!
//! No agent tells Nook that it is done, or that it asks for a permission. But an agent
//! that works keeps its screen moving, and one that waits leaves it as it is, whatever
//! it waits for. So [`Turn`] watches only when something is printed and when the user
//! types. The screen of a conversation shows what it says at once.
//!
//! [`Waiting`] says it for a user who looks elsewhere. It is slower and more careful,
//! because a task changes its column with it and the user is notified. It also needs a
//! reason to believe that silence means something: the agent has shown that it moves its
//! screen while it works, or it was never given anything to do. Of an agent that works
//! without a sign, nothing is said.

use std::time::{Duration, SystemTime};

/// How long an agent that works can be quiet. While it works, it moves its screen more
/// often than this.
const QUIET: Duration = Duration::from_secs(2);

/// How long after a key or another size the agent only draws the answer to it, which
/// is no work.
const ECHO: Duration = Duration::from_millis(500);

/// How long an agent is quiet before its task says that it waits for the user.
pub(crate) const WAITS_AFTER: Duration = Duration::from_secs(10);

/// How long the screen of an agent has to move on its own to show that it works.
const WORKS_AFTER: Duration = Duration::from_secs(2);

/// Whose turn it is, from the output of the agent and the input of the user.
#[derive(Debug, Clone)]
pub struct Turn {
    /// When the agent last did something on its own, or got a message.
    active_at: Option<SystemTime>,
    /// When the agent was last given a reason to draw without working.
    stirred_at: SystemTime,
}

impl Turn {
    /// The turn of the user, for an agent that begins to draw at `now`.
    #[must_use]
    pub fn new(now: SystemTime) -> Self {
        Self {
            active_at: None,
            stirred_at: now,
        }
    }

    /// Whether the agent works.
    #[must_use]
    pub fn works(&self, now: SystemTime) -> bool {
        is_within(self.active_at, QUIET, now)
    }

    /// Takes in that the user typed something or that the screen has another size.
    pub fn stirred(&mut self, now: SystemTime) {
        self.stirred_at = now;
    }

    /// Takes in that the user broke off what the agent did. What it draws next is no work.
    pub(crate) fn broken_off(&mut self, now: SystemTime) {
        self.stirred_at = now;
        self.active_at = None;
    }

    /// Takes in that the user sent a message.
    pub fn told(&mut self, now: SystemTime) {
        self.stirred_at = now;
        self.active_at = Some(now);
    }

    /// Takes in that the agent printed something. Returns whether that is work.
    pub fn printed(&mut self, now: SystemTime) -> bool {
        let is_work = self.works(now) || !is_within(Some(self.stirred_at), ECHO, now);
        if is_work {
            self.active_at = Some(now);
        }
        is_work
    }
}

/// Whether an agent waits for a user who does not look at its screen.
#[derive(Debug, Clone)]
pub(crate) struct Waiting {
    turn: Turn,
    /// Whether the agent was given something to do. One that was not can only wait.
    has_work: bool,
    /// When the screen began to move on its own, if it has not rested since.
    moves_since: Option<SystemTime>,
    /// Whether the agent has shown that it moves its screen while it works.
    has_moved: bool,
    /// When it last worked. A short movement while it waits does not count.
    worked_at: SystemTime,
}

impl Waiting {
    /// For an agent that starts at `now`.
    pub(crate) fn new(now: SystemTime, has_work: bool) -> Self {
        Self {
            turn: Turn::new(now),
            has_work,
            moves_since: None,
            has_moved: false,
            worked_at: now,
        }
    }

    /// Whether the agent waits. It is false if that cannot be known.
    pub(crate) fn waits(&self, now: SystemTime) -> bool {
        let is_known = self.has_moved || !self.has_work;
        is_known && !is_within(Some(self.worked_at), WAITS_AFTER, now)
    }

    /// Like [`Turn::stirred`].
    pub(crate) fn stirred(&mut self, now: SystemTime) {
        self.turn.stirred(now);
    }

    /// Takes in that the user pressed Enter. `is_message` is whether that gave the agent
    /// something to do.
    pub(crate) fn told(&mut self, now: SystemTime, is_message: bool) {
        self.turn.told(now);
        self.moves_since = None;
        self.worked_at = now;
        self.has_work |= is_message;
    }

    /// Takes in that the user broke off what the agent did. If it is quiet from now on, it waits,
    /// also if it has not shown yet how it looks while it works.
    pub(crate) fn broken_off(&mut self, now: SystemTime) {
        self.turn.broken_off(now);
        self.has_work = false;
    }

    /// Lets what the screen does from now on count as a new movement.
    pub(crate) fn moves_anew(&mut self) {
        self.moves_since = None;
    }

    /// Takes in that the agent printed something. Returns whether its screen moves for long enough to
    /// show that it works.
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

/// Whether `now` is less than `time` after `since`. A clock that was set back does not
/// make it longer.
fn is_within(since: Option<SystemTime>, time: Duration, now: SystemTime) -> bool {
    since.is_some_and(|since| now.duration_since(since).is_ok_and(|ago| ago < time))
}

#[cfg(test)]
mod tests;
