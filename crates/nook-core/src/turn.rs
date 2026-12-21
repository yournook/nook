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
const WAITS_AFTER: Duration = Duration::from_secs(10);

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

    /// Takes in that the agent printed something.
    pub(crate) fn printed(&mut self, now: SystemTime) {
        let waited = self.waits(now);
        if !self.turn.works(now) {
            self.moves_since = None;
        }
        if !self.turn.printed(now) {
            return;
        }
        let since = *self.moves_since.get_or_insert(now);
        let is_moving = !is_within(Some(since), WORKS_AFTER, now);
        self.has_moved |= is_moving;
        if is_moving || !waited {
            self.worked_at = now;
        }
    }
}

/// Whether `now` is less than `time` after `since`. A clock that was set back does not
/// make it longer.
fn is_within(since: Option<SystemTime>, time: Duration, now: SystemTime) -> bool {
    since.is_some_and(|since| now.duration_since(since).is_ok_and(|ago| ago < time))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::{Turn, Waiting};

    fn at(millis: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_hours(1) + Duration::from_millis(millis)
    }

    #[test]
    fn an_agent_works_until_it_is_quiet_for_two_seconds() {
        let mut turn = Turn::new(at(0));
        assert!(!turn.works(at(0)));

        turn.told(at(1_000));
        assert!(turn.works(at(2_999)));
        assert!(!turn.works(at(3_000)));

        assert!(turn.printed(at(2_999)));
        assert!(turn.works(at(4_998)));
        assert!(!turn.works(at(4_999)));
    }

    #[test]
    fn what_is_drawn_within_half_a_second_of_a_key_is_no_work() {
        let mut turn = Turn::new(at(0));
        assert!(!turn.printed(at(499)), "it draws its screen at the start");
        assert!(!turn.works(at(499)));
        assert!(turn.printed(at(500)));
        assert!(turn.works(at(500)));

        turn.stirred(at(5_000));
        assert!(!turn.printed(at(5_499)));
        assert!(!turn.works(at(5_499)));
        assert!(turn.printed(at(5_500)));

        // While it works, all that it prints is work.
        turn.stirred(at(6_000));
        assert!(turn.printed(at(6_001)));

        // Also after a message, which stirs it too.
        turn.told(at(20_000));
        assert!(turn.printed(at(20_001)));
        let mut turn = Turn::new(at(0));
        turn.told(at(20_000));
        assert!(turn.works(at(20_000)));
    }

    /// Lets the agent print ten times a second, from `from` to `to`.
    fn moves(waiting: &mut Waiting, from: u64, to: u64) {
        for now in (from..=to).step_by(100) {
            waiting.printed(at(now));
        }
    }

    #[test]
    fn an_agent_that_moved_its_screen_waits_after_ten_quiet_seconds() {
        let mut waiting = Waiting::new(at(0), true);
        moves(&mut waiting, 1_000, 3_000);
        assert!(!waiting.waits(at(3_000)));
        assert!(!waiting.waits(at(12_999)));
        assert!(waiting.waits(at(13_000)));

        // The user looks at it and begins to type.
        waiting.stirred(at(20_000));
        waiting.printed(at(20_010));
        assert!(waiting.waits(at(20_010)));

        waiting.told(at(21_000), true);
        assert!(!waiting.waits(at(21_000)));
        assert!(!waiting.waits(at(30_999)));
        assert!(waiting.waits(at(31_000)));
    }

    #[test]
    fn an_agent_that_waits_goes_on_once_its_screen_moves_for_two_seconds() {
        let mut waiting = Waiting::new(at(0), true);
        moves(&mut waiting, 1_000, 3_000);

        // It draws something once in a while.
        for now in [20_000, 22_000, 24_000] {
            waiting.printed(at(now));
            assert!(waiting.waits(at(now)), "{now}");
        }

        moves(&mut waiting, 30_000, 31_900);
        assert!(waiting.waits(at(31_900)));
        waiting.printed(at(32_000));
        assert!(!waiting.waits(at(32_000)));
        assert!(!waiting.waits(at(41_999)));
        assert!(waiting.waits(at(42_000)));
    }

    #[test]
    fn nothing_is_said_of_an_agent_that_works_without_a_sign() {
        let mut waiting = Waiting::new(at(0), true);
        moves(&mut waiting, 1_000, 2_900);
        assert!(!waiting.waits(at(60_000)));

        // What moved before a message does not count for what moves after it.
        moves(&mut waiting, 61_000, 62_000);
        waiting.told(at(62_050), true);
        moves(&mut waiting, 62_100, 64_000);
        assert!(!waiting.waits(at(120_000)));

        moves(&mut waiting, 130_000, 132_000);
        assert!(waiting.waits(at(142_000)));
    }

    #[test]
    fn an_agent_without_work_waits_until_it_gets_some() {
        let mut waiting = Waiting::new(at(0), false);
        assert!(!waiting.waits(at(9_999)));
        assert!(waiting.waits(at(10_000)));

        waiting.told(at(11_000), false);
        assert!(!waiting.waits(at(20_999)));
        assert!(waiting.waits(at(21_000)), "it only got an answer");

        waiting.told(at(22_000), true);
        assert!(!waiting.waits(at(60_000)));
    }
}
