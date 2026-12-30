//! The parts that every screen is built from, as `docs/terminal-ui-design.md`
//! describes them: rows, buttons, boxes, and chosen rows.

use std::borrow::Cow;
use std::ops::RangeInclusive;

use crate::keys::{self, Press};
use crate::motion::Motion;
use crate::text::{width, wrap};
use crate::theme::{Hue, Theme};
use crate::ui_settings::{KeyAction, Keys};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};

/// What decides how a part looks, apart from the part itself.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Look {
    pub(crate) theme: Theme,
    /// Where the pointer of the mouse is, if something there can be clicked.
    pub(crate) pointer: Option<Position>,
    /// One for the whole drawing, so that all marks turn together.
    pub(crate) motion: Motion,
    /// Whether the last row lists keys. Without it, a message is there and not above it.
    pub(crate) has_hints: bool,
}

impl Look {
    pub(crate) fn is_over(self, area: Rect) -> bool {
        self.pointer.is_some_and(|pointer| area.contains(pointer))
    }
}

/// Something that can be done now. A click on it is the same as its key.
#[derive(Debug, Clone)]
pub(crate) struct Button {
    press: Press,
    /// How the key is called. Empty if it has none.
    label: Cow<'static, str>,
    /// What it does.
    name: Cow<'static, str>,
    /// The color that fills it, if it is a main button.
    fill: Option<Hue>,
    /// The color of its name, if it is not filled and has one.
    hue: Option<Hue>,
    /// Whether its key only says why it cannot be done now. Its name says so too.
    is_dim: bool,
}

impl Button {
    pub(crate) fn new(
        press: impl Into<Press>,
        label: impl Into<Cow<'static, str>>,
        name: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self {
            press: press.into(),
            label: label.into(),
            name: name.into(),
            fill: None,
            hue: None,
            is_dim: false,
        }
    }

    /// One for `action`, with the key that it has in `keys`.
    pub(crate) fn of(keys: &Keys, action: KeyAction, name: impl Into<Cow<'static, str>>) -> Self {
        Self::new(Press::Do(action), keys::label(keys, action), name)
    }

    pub(crate) fn press(&self) -> Press {
        self.press
    }

    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// The same, for something that cannot be done now.
    pub(crate) fn dimmed(self) -> Self {
        Self {
            is_dim: true,
            ..self
        }
    }

    /// The same, filled with a color.
    pub(crate) fn filled(self, hue: Hue) -> Self {
        Self {
            fill: Some(hue),
            ..self
        }
    }

    /// The same, with a name in a color.
    pub(crate) fn named(self, hue: Hue) -> Self {
        Self {
            hue: Some(hue),
            ..self
        }
    }

    /// Where its name begins, from its label on.
    pub(crate) fn name_at(&self) -> u16 {
        match columns(&self.label) {
            0 => 0,
            label => label + 1,
        }
    }

    /// The colors of its ground, its key, and its name.
    pub(crate) fn styles(&self, theme: Theme, is_under_the_pointer: bool) -> [Style; 3] {
        let (ground, hover) = (theme.ground(Hue::Surface), theme.ground(Hue::Hover));
        let (key, text) = (theme.bold(Hue::Yellow), theme.fg(Hue::Text));
        match self.fill {
            Some(hue) => {
                let filled = theme.filled(hue).add_modifier(Modifier::BOLD);
                [theme.filled(hue), filled, filled]
            }
            None if self.is_dim => [ground, theme.fg(Hue::Dim), theme.fg(Hue::Dim)],
            None if is_under_the_pointer => [hover, key, theme.bold(Hue::Text)],
            None => [ground, key, self.hue.map_or(text, |hue| theme.bold(hue))],
        }
    }

    pub(crate) fn width(&self) -> u16 {
        self.name_at() + columns(&self.name) + 2
    }
}

/// A letter that is pressed with ctrl.
pub(crate) fn control(letter: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(letter), KeyModifiers::CONTROL)
}

/// The width of a text as the buffer counts it.
pub(crate) fn columns(text: &str) -> u16 {
    u16::try_from(width(text)).unwrap_or(u16::MAX)
}

/// The first row to show of a list with `total` rows and `room` for some of them, so that
/// the rows `kept` are in view. It moves as little as it can from `first`.
pub(crate) fn scrolled(
    first: usize,
    kept: Option<RangeInclusive<usize>>,
    room: usize,
    total: usize,
) -> usize {
    let first = first.min(total.saturating_sub(room));
    kept.map_or(first, |kept| {
        let least = (kept.end() + 1).saturating_sub(room);
        first.max(least).min(*kept.start())
    })
}

/// How many of the `total` rows of a list are above and below the `room` rows from `first`,
/// for [`Ui::hint`](crate::ui::Ui::hint). Empty if all of them are in view.
pub(crate) fn out_of_view(first: usize, room: usize, total: usize) -> String {
    let below = total.saturating_sub(first + room);
    if first + below == 0 {
        return String::new();
    }
    format!("↑ {first}  ↓ {below} more")
}

/// The rows of `error`, and how many of the `rows` of a list are left for it. The
/// error has the row below the list, and as many of the list as it needs, as long as
/// one of them is left.
pub(crate) fn error_below_list(error: Option<&str>, width: u16, rows: u16) -> (Vec<String>, u16) {
    let Some(error) = error else {
        return (Vec::new(), rows);
    };
    let error = wrap(error, usize::from(width), usize::from(rows.max(1)));
    let taken = u16::try_from(error.len()).unwrap_or(1) - 1;
    (error, rows - taken)
}

#[cfg(test)]
mod tests;
