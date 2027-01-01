//! A message that only confirms what was done goes away on its own.
//!
//! Its time begins with the first drawing that has it, so a message that waits until a dialog is
//! closed has all of it.

use std::time::{Duration, SystemTime};

use crate::app::{App, Bottom};

pub(crate) const STAYS: Duration = Duration::from_secs(4);

impl Bottom {
    pub(crate) fn done(text: impl Into<String>) -> Self {
        Self::Done {
            text: text.into(),
            since: None,
        }
    }
}

impl App {
    pub(crate) fn message_goes_in(&self) -> Option<Duration> {
        let Bottom::Done {
            since: Some(since), ..
        } = self.bottom
        else {
            return None;
        };
        let shown = self.clock.duration_since(since).unwrap_or_default();
        Some(STAYS.saturating_sub(shown))
    }

    /// Takes the message away if its time is over, and says what waited.
    pub(crate) fn set_clock(&mut self, now: SystemTime) {
        self.clock = now;
        self.look_at_the_board();
        self.note_the_choice();
        self.ask_about_settings_again();
        if self.message_goes_in() == Some(Duration::ZERO) {
            self.bottom = Bottom::Keys;
            self.say_what_waited();
        }
    }
}

#[cfg(test)]
mod tests;
