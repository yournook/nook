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
