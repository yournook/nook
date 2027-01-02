//! When an agent has to hear that its run is nearly over, so that it can end by itself, and what it
//! hears.

use std::time::{Duration, Instant};

use jiff::Zoned;
use nook_protocol::note::DONE;

const MINUTE: Duration = Duration::from_mins(1);

/// A longer limit leaves no more time than this, because what an agent has to do at its end does
/// not grow with what it did before.
const LONGEST: Duration = Duration::from_mins(15);

/// Before the next try to tell the agent. A try can make an operation wait for a moment, and an
/// agent can have many operations in this time.
const PAUSE: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub(super) struct Ending {
    at: Instant,
    /// The agent hears it from then on.
    tell_from: Instant,
    /// It hears it once.
    pub(super) is_told: bool,
    /// Its work never counts as unfinished.
    only_solves: bool,
}

impl Ending {
    pub(super) fn new(now: Instant, limit: Duration, only_solves: bool) -> Self {
        Self {
            at: now + limit,
            tell_from: now + limit.saturating_sub(before_the_end(limit)),
            is_told: false,
            only_solves,
        }
    }

    /// The agent could not be told `now`.
    pub(super) fn put_off(&mut self, now: Instant) {
        self.tell_from = now + PAUSE;
    }

    /// What to tell the agent now, if so, until it [is told](Self::is_told). An agent that does not
    /// read it `at_once` does so when a command of any length has ended.
    pub(super) fn tells(&self, now: Instant, at_once: bool) -> Option<String> {
        if self.is_told || now < self.tell_from {
            return None;
        }
        let left = self.at.saturating_duration_since(now);
        let end = Zoned::now() + left;
        Some(text(&end, at_once.then_some(left), self.only_solves))
    }
}

/// The last sixth, but at least a minute, unless that is more than half of the limit.
fn before_the_end(limit: Duration) -> Duration {
    (limit / 6).clamp(MINUTE, LONGEST).min(limit / 2)
}

/// It says what is so and why, because an agent can take a bare order that does not come from its
/// user for an attack. Without `left`, the agent has to look at its clock.
///
/// It does not ask for a note about what is missing: a note stays until a person decides, so it
/// would hold the task back even after another run has finished the work.
fn text(end: &Zoned, left: Option<Duration>, only_solves: bool) -> String {
    let left = left.map_or_else(String::new, |left| match left.as_secs() / 60 {
        0 => ", in less than a minute".to_owned(),
        1 => ", in about 1 minute".to_owned(),
        minutes => format!(", in about {minutes} minutes"),
    });
    let end = end.strftime("%H:%M:%S (UTC%:z)");
    let without = if only_solves {
        ""
    } else {
        " Without that line, nook takes the work as unfinished."
    };
    format!(
        "nook, which runs you for the user, stops this run at {end}{left}, when its time limit is \
         over, also in the middle of an edit or a command. The worktree then stays as it is. So \
         please bring it into a state that can stay now: finish or take back what is half done, \
         and repair what you broke on purpose, such as for a test. Then end your work with your \
         last message. If anything of your task is not done, say there what is missing. That needs \
         no note. If all of it is done, end the message with a line that has only {DONE}, after a \
         note if you leave one.{without} Your work is \
         checked after you end by yourself."
    )
}

#[cfg(test)]
mod tests;
