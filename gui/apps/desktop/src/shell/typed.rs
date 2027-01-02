//! Keeps what a person types for one thing from another one that came to the front by itself. There,
//! a letter can ask for an approval, and enter says yes.

use std::time::{Duration, Instant};

use gpui::Keystroke;

/// Long enough to look up.
const MOMENT: Duration = Duration::from_millis(400);
/// Somebody who writes makes no longer pauses between two letters.
const PAUSE: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Typed {
    /// When the last letter came.
    last: Option<Instant>,
    /// The last key or click.
    touched: Option<Instant>,
    hush: Option<Hush>,
    touches: u64,
}

/// Every key goes nowhere.
struct Hush {
    until: Instant,
    /// Somebody was writing when it began, so it lasts as long as they go on.
    writes: bool,
}

impl Typed {
    /// Something closed by itself, or something else came into its place.
    pub fn hush(&mut self, now: Instant) {
        let wrote = { self.last }.is_some_and(|last| now.saturating_duration_since(last) < PAUSE);
        let writes = wrote || { self.hush.as_ref() }.is_some_and(|it| it.writes && now < it.until);
        let until = now + if writes { PAUSE } else { MOMENT };
        self.hush = Some(Hush { until, writes });
    }

    /// Returns whether the key goes nowhere.
    pub fn press(&mut self, key: &Keystroke, now: Instant) -> bool {
        self.touched = Some(now);
        let is_enter = key.key == "enter";
        // Nobody writes with them.
        let is_command = key.modifiers.platform && !is_enter;
        if let Some(hush) = self
            .hush
            .as_mut()
            .filter(|it| now < it.until && !is_command)
        {
            if hush.writes {
                hush.until = now + PAUSE;
            }
            return true;
        }
        self.hush = None;
        // Held, an enter comes again without the person.
        if !is_enter {
            self.touches += 1;
        }
        let is_letter = key.key.chars().count() == 1 || ["space", "backspace"].contains(&&*key.key);
        if is_letter && !key.modifiers.platform && !key.modifiers.control {
            self.last = Some(now);
        }
        false
    }

    pub fn click(&mut self, now: Instant) {
        self.touched = Some(now);
        self.touches += 1;
    }

    /// Whether nobody is in the middle of something.
    #[must_use]
    pub fn rests(&self, now: Instant) -> bool {
        { self.touched }.is_none_or(|at| now.saturating_duration_since(at) >= PAUSE)
    }

    /// How often the person did something: pressed a key, other than enter, or clicked.
    #[must_use]
    pub fn touches(&self) -> u64 {
        self.touches
    }
}
