//! What a terminal sends to the program in it for a key, a paste, and the mouse.
//!
//! The terminal of the user reports keys to the UI in its own way, which can be
//! another one than the agent expects. So each key is encoded again as an xterm
//! does, which is what the terminal of the agent calls itself, in the modes that the
//! agent has set.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use vt100::{MouseProtocolEncoding, MouseProtocolMode, Screen};

/// The bytes for `key`, or none for a key that an xterm does not send.
pub(crate) fn key(key: KeyEvent, screen: &Screen) -> Vec<u8> {
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    let simple = |bytes: &[u8]| {
        let mut all = if alt { vec![0x1b] } else { Vec::new() };
        all.extend_from_slice(bytes);
        all
    };
    match key.code {
        KeyCode::Char(char) => {
            let commands = KeyModifiers::SUPER | KeyModifiers::HYPER | KeyModifiers::META;
            if key.modifiers.intersects(commands) {
                return Vec::new();
            }
            match control.then(|| control_byte(char)).flatten() {
                Some(byte) => simple(&[byte]),
                None => simple(char.encode_utf8(&mut [0; 4]).as_bytes()),
            }
        }
        // An xterm sends the same as without shift. Agents take this for a new line,
        // which terminals are told to send for it.
        KeyCode::Enter if shift => vec![0x1b, b'\r'],
        KeyCode::Enter => simple(b"\r"),
        KeyCode::Esc => simple(b"\x1b"),
        KeyCode::Tab if shift => b"\x1b[Z".to_vec(),
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Tab => simple(b"\t"),
        KeyCode::Backspace if control => simple(b"\x08"),
        KeyCode::Backspace => simple(b"\x7f"),
        KeyCode::Up => letter(b'A', key.modifiers, screen.application_cursor()),
        KeyCode::Down => letter(b'B', key.modifiers, screen.application_cursor()),
        KeyCode::Right => letter(b'C', key.modifiers, screen.application_cursor()),
        KeyCode::Left => letter(b'D', key.modifiers, screen.application_cursor()),
        KeyCode::KeypadBegin => letter(b'E', key.modifiers, screen.application_cursor()),
        KeyCode::End => letter(b'F', key.modifiers, screen.application_cursor()),
        KeyCode::Home => letter(b'H', key.modifiers, screen.application_cursor()),
        KeyCode::Insert => number(2, key.modifiers),
        KeyCode::Delete => number(3, key.modifiers),
        KeyCode::PageUp => number(5, key.modifiers),
        KeyCode::PageDown => number(6, key.modifiers),
        KeyCode::F(function @ 1..=4) => letter(b'O' + function, key.modifiers, true),
        KeyCode::F(function @ 5..=20) => {
            const NUMBERS: [u8; 16] = [
                15, 17, 18, 19, 20, 21, 23, 24, 25, 26, 28, 29, 31, 32, 33, 34,
            ];
            number(NUMBERS[usize::from(function - 5)], key.modifiers)
        }
        _ => Vec::new(),
    }
}

/// The control character of a key that is pressed with ctrl. The digits are those
/// that a terminal has always had for the characters without a letter.
fn control_byte(char: char) -> Option<u8> {
    Some(match char.to_ascii_lowercase() {
        letter @ 'a'..='z' => letter as u8 & 0x1f,
        ' ' | '@' | '2' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '~' | '6' => 0x1e,
        '_' | '/' | '-' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

/// The number that stands for the modifiers in a sequence, or `None` without any.
fn modifier_number(modifiers: KeyModifiers) -> Option<u8> {
    let number = [
        (KeyModifiers::SHIFT, 1),
        (KeyModifiers::ALT, 2),
        (KeyModifiers::CONTROL, 4),
    ]
    .into_iter()
    .filter(|&(modifier, _)| modifiers.contains(modifier))
    .map(|(_, value)| value)
    .sum::<u8>();
    (number > 0).then_some(number + 1)
}

/// A key whose sequence ends with a letter. `application` is whether it begins with
/// `ESC O` as long as no modifier is pressed.
fn letter(letter: u8, modifiers: KeyModifiers, application: bool) -> Vec<u8> {
    let end = char::from(letter);
    match modifier_number(modifiers) {
        Some(number) => format!("\x1b[1;{number}{end}"),
        None if application => format!("\x1bO{end}"),
        None => format!("\x1b[{end}"),
    }
    .into_bytes()
}

/// A key whose sequence has a number.
fn number(key: u8, modifiers: KeyModifiers) -> Vec<u8> {
    match modifier_number(modifiers) {
        Some(number) => format!("\x1b[{key};{number}~"),
        None => format!("\x1b[{key}~"),
    }
    .into_bytes()
}

/// The bytes for pasted `text`. A line ends as if `enter` was pressed. Other control
/// characters are left out, so that the text cannot end the paste or press a key.
pub(crate) fn paste(text: &str, screen: &Screen) -> Vec<u8> {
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

/// The bytes for what the mouse did at the cell (`x`, `y`) of the agent's screen,
/// counted from 0, or `None` if the agent did not ask for it.
pub(crate) fn mouse(
    kind: MouseEventKind,
    modifiers: KeyModifiers,
    (x, y): (u16, u16),
    screen: &Screen,
) -> Option<Vec<u8>> {
    use MouseProtocolMode::{AnyMotion, ButtonMotion, None as Off, Press, PressRelease};
    let button = |button| match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    };
    let mode = screen.mouse_protocol_mode();
    let (code, is_wanted) = match kind {
        MouseEventKind::Down(which) => (button(which), mode != Off),
        MouseEventKind::Up(which) => (button(which), !matches!(mode, Off | Press)),
        MouseEventKind::Drag(which) => {
            (32 + button(which), matches!(mode, ButtonMotion | AnyMotion))
        }
        MouseEventKind::Moved => (35, mode == AnyMotion),
        MouseEventKind::ScrollUp => (64, mode != Off),
        MouseEventKind::ScrollDown => (65, mode != Off),
        MouseEventKind::ScrollLeft => (66, mode != Off),
        MouseEventKind::ScrollRight => (67, mode != Off),
    };
    if !is_wanted {
        return None;
    }
    let is_release = matches!(kind, MouseEventKind::Up(_));
    let pressed = [
        (KeyModifiers::SHIFT, 4),
        (KeyModifiers::ALT, 8),
        (KeyModifiers::CONTROL, 16),
    ]
    .into_iter()
    .filter(|&(modifier, _)| mode != Press && modifiers.contains(modifier))
    .map(|(_, value)| value)
    .sum::<u16>();
    let (x, y) = (x + 1, y + 1);
    let encoding = screen.mouse_protocol_encoding();
    debug_assert!(matches!(
        mode,
        Press | PressRelease | ButtonMotion | AnyMotion
    ));
    if encoding == MouseProtocolEncoding::Sgr {
        let end = if is_release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{};{x};{y}{end}", code + pressed).into_bytes());
    }
    // The older forms do not say which button was released.
    let code = if is_release { 3 } else { code } + pressed;
    let mut bytes = b"\x1b[M".to_vec();
    for value in [code, x, y] {
        let value = value + 32;
        match encoding {
            MouseProtocolEncoding::Utf8 => {
                let char = char::from_u32(u32::from(value))?;
                bytes.extend_from_slice(char.encode_utf8(&mut [0; 4]).as_bytes());
            }
            // One that is further away cannot be said.
            _ => bytes.push(u8::try_from(value).ok()?),
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests;
