use std::num::NonZeroU16;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use vt100::Parser;

const NONE: KeyModifiers = KeyModifiers::NONE;
const SHIFT: KeyModifiers = KeyModifiers::SHIFT;
const ALT: KeyModifiers = KeyModifiers::ALT;
const CONTROL: KeyModifiers = KeyModifiers::CONTROL;

/// A screen on which the agent has printed `modes`.
fn screen(modes: &str) -> Parser {
    let size = |size| NonZeroU16::new(size).unwrap();
    let mut parser = Parser::new(size(24), size(80), 0);
    parser.process(modes.as_bytes());
    parser
}

#[track_caller]
fn sends(modes: &str, code: KeyCode, modifiers: KeyModifiers, bytes: &str) {
    let sent = super::key(KeyEvent::new(code, modifiers), screen(modes).screen());
    assert_eq!(
        String::from_utf8(sent).unwrap(),
        bytes,
        "{code:?} {modifiers:?}"
    );
}

#[test]
fn a_key_is_what_an_xterm_sends() {
    for (code, modifiers, bytes) in [
        (KeyCode::Char('a'), NONE, "a"),
        (KeyCode::Char('A'), SHIFT, "A"),
        (KeyCode::Char('検'), NONE, "検"),
        (KeyCode::Char('é'), ALT, "\x1bé"),
        (KeyCode::Char('c'), CONTROL, "\x03"),
        (KeyCode::Char('C'), CONTROL.union(SHIFT), "\x03"),
        (KeyCode::Char('b'), CONTROL.union(ALT), "\x1b\x02"),
        (KeyCode::Char(' '), CONTROL, "\0"),
        (KeyCode::Char('4'), CONTROL, "\x1c"),
        (KeyCode::Char('7'), CONTROL, "\x1f"),
        (KeyCode::Enter, NONE, "\r"),
        (KeyCode::Enter, SHIFT, "\x1b\r"),
        (KeyCode::Enter, ALT, "\x1b\r"),
        (KeyCode::Esc, NONE, "\x1b"),
        (KeyCode::Tab, NONE, "\t"),
        (KeyCode::BackTab, SHIFT, "\x1b[Z"),
        (KeyCode::Backspace, NONE, "\x7f"),
        (KeyCode::Backspace, ALT, "\x1b\x7f"),
        (KeyCode::Up, NONE, "\x1b[A"),
        (KeyCode::Left, ALT, "\x1b[1;3D"),
        (KeyCode::Right, CONTROL.union(SHIFT), "\x1b[1;6C"),
        (KeyCode::Home, NONE, "\x1b[H"),
        (KeyCode::Delete, NONE, "\x1b[3~"),
        (KeyCode::PageUp, CONTROL, "\x1b[5;5~"),
        (KeyCode::F(1), NONE, "\x1bOP"),
        (KeyCode::F(4), SHIFT, "\x1b[1;2S"),
        (KeyCode::F(5), NONE, "\x1b[15~"),
        (KeyCode::F(12), NONE, "\x1b[24~"),
        // A shortcut of the system is no letter.
        (KeyCode::Char('v'), KeyModifiers::SUPER, ""),
    ] {
        sends("", code, modifiers, bytes);
    }
}

#[test]
fn the_arrows_follow_the_mode_of_the_cursor_keys() {
    sends("\x1b[?1h", KeyCode::Up, NONE, "\x1bOA");
    sends("\x1b[?1h", KeyCode::End, NONE, "\x1bOF");
    sends("\x1b[?1h", KeyCode::Up, SHIFT, "\x1b[1;2A");
}

#[test]
fn a_paste_is_marked_if_the_agent_asked_for_it_and_cannot_press_a_key() {
    let paste =
        |modes, text| String::from_utf8(super::paste(text, screen(modes).screen())).unwrap();

    assert_eq!(paste("", "one\n\ttwo\r\nthree"), "one\r\ttwo\rthree");
    assert_eq!(
        paste("\x1b[?2004h", "one\n\x1b[201~two\x03"),
        "\x1b[200~one\r[201~two\x1b[201~"
    );
}

#[test]
fn the_mouse_is_sent_only_as_far_as_the_agent_asked_for_it() {
    let (press, release, drag, moved, wheel) = (
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
        MouseEventKind::Drag(MouseButton::Left),
        MouseEventKind::Moved,
        MouseEventKind::ScrollUp,
    );
    for (mode, wanted) in [
        ("", [false, false, false, false, false]),
        ("\x1b[?9h", [true, false, false, false, true]),
        ("\x1b[?1000h", [true, true, false, false, true]),
        ("\x1b[?1002h", [true, true, true, false, true]),
        ("\x1b[?1003h", [true, true, true, true, true]),
    ] {
        let parser = screen(mode);
        let sent = [press, release, drag, moved, wheel]
            .map(|kind| super::mouse(kind, NONE, (0, 0), parser.screen()).is_some());
        assert_eq!(sent, wanted, "{mode:?}");
    }
    let of = |modes, kind, modifiers, at| {
        super::mouse(kind, modifiers, at, screen(modes).screen())
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    };
    let sgr = "\x1b[?1003h\x1b[?1006h";
    assert_eq!(of(sgr, press, NONE, (4, 9)).unwrap(), "\x1b[<0;5;10M");
    assert_eq!(of(sgr, release, NONE, (4, 9)).unwrap(), "\x1b[<0;5;10m");
    assert_eq!(
        of(sgr, wheel, CONTROL, (300, 0)).unwrap(),
        "\x1b[<80;301;1M"
    );
    let old = "\x1b[?1000h";
    assert_eq!(of(old, press, NONE, (0, 1)).unwrap(), "\x1b[M !\"");
    assert_eq!(of(old, release, NONE, (0, 1)).unwrap(), "\x1b[M#!\"");
    assert_eq!(of(old, press, NONE, (300, 0)), None, "it is too far away");
}
