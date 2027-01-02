//! A key as the file has it, and as GPUI does.

use gpui::Keystroke;
use nook_app_model::nook_client::ui_settings::{Code, Key, Sequence};

/// Apart from a character and `f1` to `f12`, with the name of GPUI first.
const NAMES: [(&str, &str); 14] = [
    ("enter", "enter"),
    ("escape", "esc"),
    ("tab", "tab"),
    ("backspace", "backspace"),
    ("delete", "delete"),
    ("insert", "insert"),
    ("home", "home"),
    ("end", "end"),
    ("pageup", "pageup"),
    ("pagedown", "pagedown"),
    ("up", "up"),
    ("down", "down"),
    ("left", "left"),
    ("right", "right"),
];

/// `None` for a key that has no name in the file, such as shift alone.
#[must_use]
pub fn key_of(pressed: &Keystroke) -> Option<Key> {
    let (key, held) = (pressed.key.as_str(), pressed.modifiers);
    let mut chars = key.chars();
    let code = match (chars.next(), chars.next()) {
        (Some(char), None) if held.shift => Code::Char(char.to_ascii_uppercase()),
        (Some(char), None) => Code::Char(char),
        _ if key == "space" => Code::Char(' '),
        _ => match NAMES.iter().find(|(name, _)| *name == key) {
            Some((_, name)) => Code::Named(name),
            None => Code::F(key.strip_prefix('f')?.parse().ok()?),
        },
    };
    Some(Key {
        code,
        ctrl: held.control,
        alt: held.alt,
        // A character is another one with it.
        shift: held.shift && !matches!(code, Code::Char(_)),
        cmd: held.platform,
    })
}

/// As [`gpui::KeyBinding`] reads it.
pub(super) fn of_gpui(keys: Sequence) -> String {
    let both = [Some(keys.first), keys.then];
    let both: Vec<_> = both.into_iter().flatten().map(one_of_gpui).collect();
    both.join(" ")
}

fn one_of_gpui(key: Key) -> String {
    let held = [
        (key.ctrl, "ctrl-"),
        (key.alt, "alt-"),
        (key.shift, "shift-"),
        (key.cmd, "cmd-"),
    ];
    let held = held.into_iter().filter(|(is_held, _)| *is_held);
    let held: String = held.map(|(_, name)| name).collect();
    match key.code {
        Code::Char(' ') => format!("{held}space"),
        // A capital letter reads as one with shift.
        Code::Char(char) => format!("{held}{char}"),
        Code::F(number) => format!("{held}f{number}"),
        Code::Named(name) => {
            let of_gpui = NAMES.iter().find(|(_, it)| *it == name);
            format!("{held}{}", of_gpui.map_or(name, |(it, _)| it))
        }
    }
}
