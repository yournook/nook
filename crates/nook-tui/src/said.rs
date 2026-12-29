//! A message that only confirms what was done goes away on its own.
//!
//! Its time begins with the first drawing that has it, so a message that waits until a
//! dialog is closed has all of it. The message has that time with it, so one that
//! replaces another begins anew, also if both say the same.

use std::time::{Duration, SystemTime};

use crate::app::{App, Bottom};

/// How long such a message stays.
pub(crate) const STAYS: Duration = Duration::from_secs(4);

impl Bottom {
    /// Confirms what was done, and asks nothing of the user.
    pub(crate) fn done(text: impl Into<String>) -> Self {
        Self::Done {
            text: text.into(),
            since: None,
        }
    }
}

impl App {
    /// How long it is until the message that is shown goes away on its own, if it does.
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

    /// Sets the time of the screen, and takes the message away if its time is over. What
    /// waited is said then. A group that was shown by its number is open once no digit goes on
    /// with that number, and settings that were wrong are asked about again.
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
