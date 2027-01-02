//! What is typed to an agent or into a terminal whose window has just closed or ended by itself. The keys of the
//! UI would approve a task with that, or drop one.

use std::time::Duration;

use nook_words::say;

use ratatui::crossterm::event::{Event, KeyCode, KeyModifiers};

use crate::app::{App, Bottom};
use crate::talk::is_within;

/// Who types makes no longer pause than this, so what comes after it is meant for the UI.
const TYPES_ON: Duration = Duration::from_secs(1);

impl App {
    fn types_to_someone(&self) -> bool {
        self.types_to_the_agent() || self.types_in_the_console()
    }

    /// For a `change` that nobody asked for right now: the key that the user presses next must not
    /// mean something else because of it.
    pub(crate) fn with_the_keys_kept<T>(&mut self, change: impl FnOnce(&mut Self) -> T) -> T {
        let phase = |app: &Self| app.console.as_ref().map(|it| it.phase.clone());
        let (typed, before) = (self.types_to_someone(), phase(self));
        let result = change(self);
        if phase(self) != before {
            // It has other entries now.
            self.menu = None;
        }
        if typed && !self.types_to_someone() {
            self.unheard = Some(self.clock);
        }
        result
    }

    /// The program is not there yet, or the one that the user typed to is not there anymore. A letter
    /// would clear the conversation, or do something to a task on the board.
    pub(crate) fn is_typed_to_nobody(&mut self, event: &Event) -> bool {
        let is_text = match event {
            Event::Paste(_) => true,
            Event::Key(key) => {
                key.code != KeyCode::Esc
                    && (!key.modifiers.contains(KeyModifiers::CONTROL)
                        || self.action_of(*key).is_some()
                        || self.begins(*key, false).is_some())
            }
            _ => false,
        };
        if !is_text || self.types_to_someone() {
            return false;
        }
        let is_free = !self.is_covered() && !self.bottom.asks();
        let starts = is_free && self.console.as_ref().is_some_and(|it| it.is_starting());
        if !starts && !is_within(self.unheard, TYPES_ON, self.clock) {
            return false;
        }
        self.unheard = Some(self.clock);
        let why = if let Some(console) = &self.console {
            if starts {
                console.whom.is_not_there_yet()
            } else {
                console.whom.is_gone()
            }
        } else if self.talk.is_some() {
            say!("The agent is gone, so it did not get this.")
        } else if self.bottom == Bottom::Keys {
            say!("The conversation is closed, so the agent did not get this.")
        } else {
            // The last row says already why there is no conversation.
            return true;
        };
        self.bottom = Bottom::Wrong(why.to_owned());
        true
    }
}
