//! What a terminal sends to the program in it for a key, a paste, and the mouse, as an xterm does.

use vt100::{MouseProtocolEncoding, MouseProtocolMode, Screen};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "as the keys are")]
pub struct Modifiers {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    /// Command on a Mac.
    pub platform: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// `name` is as in `escape`, `enter`, `up`, `f5`, or `c`. `None` for a key that is not for the
/// program, or that writes a character: the input method has that one.
pub(super) fn key(name: &str, modifiers: Modifiers, screen: &Screen) -> Option<Vec<u8>> {
    let Modifiers {
        control,
        alt,
        shift,
        platform,
    } = modifiers;
    if platform {
        // As in the other fields of the Mac: to the ends of the line, and all before the cursor.
        return match name {
            "left" => Some(vec![0x01]),
            "right" => Some(vec![0x05]),
            "backspace" => Some(vec![0x15]),
            _ => None,
        };
    }
    let simple = |bytes: &[u8]| {
        let mut all = if alt { vec![0x1b] } else { Vec::new() };
        all.extend_from_slice(bytes);
        all
    };
    let is_application = screen.application_cursor();
    Some(match name {
        // An xterm sends the same as without shift. Agents take this for a new line.
        "enter" if shift => vec![0x1b, b'\r'],
        "enter" => simple(b"\r"),
        "escape" => simple(b"\x1b"),
        "tab" if shift => b"\x1b[Z".to_vec(),
        "tab" => simple(b"\t"),
        "backspace" if control => simple(b"\x08"),
        "backspace" => simple(b"\x7f"),
        // The words of a shell, as the terminals of the Mac do it.
        "left" if alt && !control && !shift => b"\x1bb".to_vec(),
        "right" if alt && !control && !shift => b"\x1bf".to_vec(),
        "up" => letter('A', modifiers, is_application),
        "down" => letter('B', modifiers, is_application),
        "right" => letter('C', modifiers, is_application),
        "left" => letter('D', modifiers, is_application),
        "end" => letter('F', modifiers, is_application),
        "home" => letter('H', modifiers, is_application),
        "insert" => number(2, modifiers),
        "delete" => number(3, modifiers),
        "pageup" => number(5, modifiers),
        "pagedown" => number(6, modifiers),
        "f1" => letter('P', modifiers, true),
        "f2" => letter('Q', modifiers, true),
        "f3" => letter('R', modifiers, true),
        "f4" => letter('S', modifiers, true),
        "space" if control => simple(&[0]),
        name => {
            if let Some(function) = name.strip_prefix('f').and_then(|it| it.parse().ok()) {
                return function_number(function).map(|it| number(it, modifiers));
            }
            let mut chars = name.chars();
            let (Some(char), None, true) = (chars.next(), chars.next(), control) else {
                return None;
            };
            simple(&[control_byte(char)?])
        }
    })
}

/// From the fifth on.
fn function_number(function: usize) -> Option<u8> {
    const NUMBERS: [u8; 16] = [
        15, 17, 18, 19, 20, 21, 23, 24, 25, 26, 28, 29, 31, 32, 33, 34,
    ];
    NUMBERS.get(function.checked_sub(5)?).copied()
}

/// The digits are those that a terminal has always had for the characters without a letter.
fn control_byte(char: char) -> Option<u8> {
    Some(match char.to_ascii_lowercase() {
        letter @ 'a'..='z' => letter as u8 & 0x1f,
        '@' | '2' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '~' | '6' => 0x1e,
        '_' | '/' | '-' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

fn modifier_number(modifiers: Modifiers) -> Option<u8> {
    let number =
        u8::from(modifiers.shift) + 2 * u8::from(modifiers.alt) + 4 * u8::from(modifiers.control);
    (number > 0).then_some(number + 1)
}

/// `is_application` is whether it begins with `ESC O` as long as no modifier is pressed.
fn letter(end: char, modifiers: Modifiers, is_application: bool) -> Vec<u8> {
    match modifier_number(modifiers) {
        Some(number) => format!("\x1b[1;{number}{end}"),
        None if is_application => format!("\x1bO{end}"),
        None => format!("\x1b[{end}"),
    }
    .into_bytes()
}

fn number(key: u8, modifiers: Modifiers) -> Vec<u8> {
    match modifier_number(modifiers) {
        Some(number) => format!("\x1b[{key};{number}~"),
        None => format!("\x1b[{key}~"),
    }
    .into_bytes()
}

/// A line ends as if `enter` was pressed. Other control characters are left out, so that the text
/// cannot end the paste or press a key.
pub(super) fn paste(text: &str, screen: &Screen) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    let mut text: String = text
        .chars()
        .filter(|char| !char.is_control() || matches!(char, '\r' | '\t'))
        .collect();
    if screen.bracketed_paste() {
        text = format!("\x1b[200~{text}\x1b[201~");
    }
    text.into_bytes()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mouse {
    Down(Button),
    Up(Button),
    Drag(Button),
    WheelUp,
    WheelDown,
}

/// The cell is the column and the row, counted from 0. `None` if the program did not ask for that.
pub(super) fn mouse(
    event: Mouse,
    modifiers: Modifiers,
    (column, row): (u16, u16),
    screen: &Screen,
) -> Option<Vec<u8>> {
    use MouseProtocolMode::{AnyMotion, ButtonMotion, None as Off, Press};
    let button = |button| match button {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
    };
    let mode = screen.mouse_protocol_mode();
    let (code, is_wanted): (u16, bool) = match event {
        Mouse::Down(which) => (button(which), mode != Off),
        Mouse::Up(which) => (button(which), !matches!(mode, Off | Press)),
        Mouse::Drag(which) => (32 + button(which), matches!(mode, ButtonMotion | AnyMotion)),
        Mouse::WheelUp => (64, mode != Off),
        Mouse::WheelDown => (65, mode != Off),
    };
    if !is_wanted {
        return None;
    }
    let pressed = if mode == Press {
        0
    } else {
        4 * u16::from(modifiers.shift)
            + 8 * u16::from(modifiers.alt)
            + 16 * u16::from(modifiers.control)
    };
    let is_release = matches!(event, Mouse::Up(_));
    let (x, y) = (column + 1, row + 1);
    let encoding = screen.mouse_protocol_encoding();
    if encoding == MouseProtocolEncoding::Sgr {
        let end = if is_release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{};{x};{y}{end}", code + pressed).into_bytes());
    }
    // The older forms do not say which button was released.
    let code = if is_release { 3 } else { code } + pressed;
    let mut bytes = b"\x1b[M".to_vec();
    for value in [code, x, y] {
        let value = value + 32;
        if encoding == MouseProtocolEncoding::Utf8 {
            let char = char::from_u32(u32::from(value))?;
            bytes.extend_from_slice(char.encode_utf8(&mut [0; 4]).as_bytes());
        } else {
            // One that is further away cannot be said.
            bytes.push(u8::try_from(value).ok()?);
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use vt100::Parser;

    use super::{Button, Modifiers, Mouse, key, mouse, paste};

    fn sent(name: &str, program: &[u8]) -> Option<String> {
        let mut parser = Parser::default();
        parser.process(program);
        let mut modifiers = Modifiers::default();
        let mut name = name;
        while let Some((modifier, rest)) = name.split_once('-') {
            match modifier {
                "ctrl" => modifiers.control = true,
                "alt" => modifiers.alt = true,
                "shift" => modifiers.shift = true,
                _ => modifiers.platform = true,
            }
            name = rest;
        }
        let bytes = key(name, modifiers, parser.screen());
        bytes.map(|bytes| String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn a_key_is_sent_as_an_xterm_sends_it() {
        for (name, expected) in [
            ("enter", "\r"),
            ("shift-enter", "\x1b\r"),
            ("escape", "\x1b"),
            ("ctrl-c", "\x03"),
            ("alt-left", "\x1bb"),
            ("cmd-left", "\x01"),
            ("shift-tab", "\x1b[Z"),
            ("up", "\x1b[A"),
            ("ctrl-up", "\x1b[1;5A"),
            ("pageup", "\x1b[5~"),
            ("f5", "\x1b[15~"),
        ] {
            assert_eq!(sent(name, b"").as_deref(), Some(expected), "{name}");
        }
        assert_eq!(sent("up", b"\x1b[?1h").as_deref(), Some("\x1bOA"));
    }

    #[test]
    fn what_the_app_or_the_input_method_takes_is_not_sent() {
        for name in ["a", "shift-a", "alt-o", "cmd-c", "space", "f"] {
            assert_eq!(sent(name, b""), None, "{name}");
        }
    }

    #[test]
    fn a_paste_cannot_press_a_key() {
        let mut parser = Parser::default();
        let text = "one\ntwo\x1b[201~\x03";
        assert_eq!(paste(text, parser.screen()), b"one\rtwo[201~");
        parser.process(b"\x1b[?2004h");
        assert_eq!(
            paste(text, parser.screen()),
            b"\x1b[200~one\rtwo[201~\x1b[201~"
        );
    }

    #[test]
    fn the_mouse_is_sent_only_to_a_program_that_asked_for_it() {
        let mut parser = Parser::default();
        let down = Mouse::Down(Button::Left);
        assert_eq!(
            mouse(down, Modifiers::default(), (4, 2), parser.screen()),
            None
        );
        parser.process(b"\x1b[?1000h\x1b[?1006h");
        let sent = |event| mouse(event, Modifiers::default(), (4, 2), parser.screen());
        assert_eq!(sent(down).as_deref(), Some(b"\x1b[<0;5;3M".as_slice()));
        assert_eq!(
            sent(Mouse::WheelUp).as_deref(),
            Some(b"\x1b[<64;5;3M".as_slice())
        );
        assert_eq!(sent(Mouse::Drag(Button::Left)), None);
    }
}
