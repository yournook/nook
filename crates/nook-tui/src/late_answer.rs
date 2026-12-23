//! Leaving out the answers of a terminal that come too late.
//!
//! At the start the UI asks the terminal for its colors, and goes on without them
//! after a second. A terminal that is slower than that, such as one behind a slow
//! connection, still answers. `crossterm` does not know these answers and reports
//! them as keys: `ESC ] 11;rgb:0000/0000/0000 ESC \` is `alt+]`, the characters, and
//! `alt+\`. The `:` in it would open the command line, and what the user types next
//! would go there.

use std::collections::VecDeque;
use std::io;
use std::time::Duration;

use ratatui::crossterm::event::{self, Event, KeyCode, KeyModifiers};

/// How long the rest of an answer may take after a part of it. An `alt+]` that the
/// user pressed waits this long too.
const GAP: Duration = Duration::from_millis(50);

/// The next event of the terminal, or `None` if there is none for `within`. Without
/// `within` it waits as long as it takes.
pub(crate) fn next_event(within: Option<Duration>) -> io::Result<Option<Event>> {
    match within {
        Some(within) if !event::poll(within)? => Ok(None),
        _ => event::read().map(Some),
    }
}

/// The events of a terminal without its late answers.
pub(crate) struct Events<N> {
    next: N,
    /// What was read to see whether it is an answer, and is none.
    unread: VecDeque<Event>,
}

impl<N: FnMut(Option<Duration>) -> io::Result<Option<Event>>> Events<N> {
    /// `next` gives the events as [`next_event`] does.
    pub(crate) fn new(next: N) -> Self {
        Self {
            next,
            unread: VecDeque::new(),
        }
    }

    /// Waits for the next event that is not part of an answer.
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

/// What the answers for the color of the text and of the background begin with.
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

/// The character that `event` types.
fn character(event: &Event) -> Option<char> {
    match event {
        Event::Key(key) if (key.modifiers - KeyModifiers::SHIFT).is_empty() => key.code.as_char(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::KeyEvent;

    use super::*;

    fn key(character: char, modifiers: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char(character), modifiers))
    }

    /// The events that `crossterm` makes of `bytes`, of which `\x1b` is `alt` with the
    /// character after it. A `|` is a pause that is longer than [`GAP`].
    fn events(bytes: &str) -> Vec<Option<Event>> {
        let mut characters = bytes.chars();
        let mut events = Vec::new();
        while let Some(character) = characters.next() {
            events.push(match character {
                '|' => None,
                '\x1b' => Some(key(characters.next().unwrap(), KeyModifiers::ALT)),
                '\x07' => Some(key('g', KeyModifiers::CONTROL)),
                _ if character.is_ascii_uppercase() => Some(key(character, KeyModifiers::SHIFT)),
                _ => Some(key(character, KeyModifiers::NONE)),
            });
        }
        events
    }

    /// What is left of `bytes`.
    fn read(bytes: &str) -> Vec<Event> {
        let mut coming = events(bytes).into_iter();
        let mut events = Events::new(|within: Option<Duration>| match coming.next() {
            Some(None) if within.is_none() => Ok(coming.next().flatten()),
            Some(event) => Ok(event),
            None if within.is_some() => Ok(None),
            None => Err(io::ErrorKind::UnexpectedEof.into()),
        });
        std::iter::from_fn(|| events.read().ok()).collect()
    }

    fn keys(bytes: &str) -> Vec<Event> {
        events(bytes).into_iter().flatten().collect()
    }

    #[test]
    fn late_answers_are_left_out_and_the_keys_around_them_are_not() {
        for bytes in [
            "a\x1b]10;rgb:ffff/ffff/ffff\x1b\\\x1b]11;rgb:0000/0000/0000\x1b\\n",
            "a\x1b]11;rgb:1e1e/1E1E/2e2e\x07n",
            "a\x1b]11;rgba:0000/0000/0000/ffff\x1b\\n",
        ] {
            assert_eq!(read(bytes), keys("an"), "{bytes:?}");
        }
    }

    #[test]
    fn what_only_begins_as_an_answer_stays_as_it_was_typed() {
        for bytes in [
            "\x1b]",
            "\x1b]|11;rgb:0000/0000/0000\x1b\\",
            "\x1b]n",
            "\x1b]11;rgb:n",
            // A key in the middle, and an end as an answer has it.
            "\x1b]11;rgb:0000/n0000/0000\x1b\\",
            "\x1b]11;rgb:0000/\x1bn0000/0000\x1b\\",
            // `alt` with a character that a color can have.
            "\x1b]11;rgb:0000/\x1b0000/0000\x1b\\",
            "\x1b]12;rgb:0000/0000/0000\x1b\\",
            "\x1b]\x1b\\",
            "\x1b]1\x07",
            "11;rgb:0000/0000/0000\x1b\\",
        ] {
            assert_eq!(read(bytes), keys(bytes), "{bytes:?}");
        }
    }

    #[test]
    fn an_answer_right_after_a_key_that_begins_as_one_is_left_out() {
        assert_eq!(
            read("\x1b]1\x1b]11;rgb:0000/0000/0000\x1b\\n"),
            keys("\x1b]1n")
        );
    }
}
