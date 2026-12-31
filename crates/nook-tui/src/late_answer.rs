//! Leaving out the answers of a terminal that come too late.
//!
//! At the start the UI asks the terminal for its colors, and goes on without them after a second.
//! `crossterm` reports a later answer as keys: `ESC ] 11;rgb:0000/0000/0000 ESC \` is `alt+]`, the
//! characters, and `alt+\`. The `:` in it would open the command line, and what the user types next
//! would go there.

use std::collections::VecDeque;
use std::io;
use std::time::Duration;

use ratatui::crossterm::event::{self, Event, KeyCode, KeyModifiers};

/// How long the rest of an answer may take. An `alt+]` that the user pressed waits this long too.
const GAP: Duration = Duration::from_millis(50);

/// `None` if there is no event for `within`. Without `within` it waits as long as it takes.
pub(crate) fn next_event(within: Option<Duration>) -> io::Result<Option<Event>> {
    match within {
        Some(within) if !event::poll(within)? => Ok(None),
        _ => event::read().map(Some),
    }
}

pub(crate) struct Events<N> {
    next: N,
    /// Was read to see whether it is an answer, and is none.
    unread: VecDeque<Event>,
}

impl<N: FnMut(Option<Duration>) -> io::Result<Option<Event>>> Events<N> {
    pub(crate) fn new(next: N) -> Self {
        Self {
            next,
            unread: VecDeque::new(),
        }
    }

    pub(crate) fn read(&mut self) -> io::Result<Event> {
        loop {
            let Some(first) = self.take(None)? else {
                continue;
            };
            if !is_alt(&first, ']') {
                return Ok(first);
            }
            let mut rest = Vec::new();
            let mut text = String::new();
            let is_answer = loop {
                let Some(event) = self.take(Some(GAP))? else {
                    break false;
                };
                let ends = is_alt(&event, '\\') || is_bell(&event);
                let typed = character(&event);
                rest.push(event);
                if ends {
                    break is_color(&text);
                }
                text.extend(typed);
                if typed.is_none() || !may_become_color(&text) {
                    break false;
                }
            };
            if !is_answer {
                for event in rest.into_iter().rev() {
                    self.unread.push_front(event);
                }
                return Ok(first);
            }
        }
    }

    fn take(&mut self, within: Option<Duration>) -> io::Result<Option<Event>> {
        match self.unread.pop_front() {
            Some(event) => Ok(Some(event)),
            None => (self.next)(within),
        }
    }
}

/// For the color of the text and of the background.
const COLORS: [&str; 2] = ["10;rgb", "11;rgb"];

fn is_color(text: &str) -> bool {
    COLORS.iter().any(|color| text.starts_with(color))
}

fn may_become_color(text: &str) -> bool {
    COLORS.iter().any(|color| {
        color.starts_with(text)
            || text.strip_prefix(color).is_some_and(|value| {
                // `rgba:` has the opacity too.
                value
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() || matches!(c, ':' | '/'))
            })
    })
}

fn is_alt(event: &Event, character: char) -> bool {
    matches!(event, Event::Key(key)
        if key.code == KeyCode::Char(character) && key.modifiers == KeyModifiers::ALT)
}

/// Some terminals end an answer with this character.
fn is_bell(event: &Event) -> bool {
    matches!(event, Event::Key(key)
        if key.code == KeyCode::Char('g') && key.modifiers == KeyModifiers::CONTROL)
}

fn character(event: &Event) -> Option<char> {
    match event {
        Event::Key(key) if (key.modifiers - KeyModifiers::SHIFT).is_empty() => key.code.as_char(),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
