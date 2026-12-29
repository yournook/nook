//! The parts that every screen is built from, as `docs/terminal-ui-design.md`
//! describes them: rows, buttons, boxes, and chosen rows.

use std::borrow::Cow;
use std::ops::RangeInclusive;

use nook_core::ui_settings::{KeyAction, Keys};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};

use crate::canvas::{Border, Canvas};
use crate::keys::{self, Press};
use crate::motion::Motion;
use crate::text::{fit, fit_end, width, wrap};
use crate::theme::{Hue, Theme};
use crate::ui::Does;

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

/// Draws `buttons` in `row`, from its left. One that does not fit is left out.
/// Returns the columns they took, with one empty cell after each.
pub(crate) fn buttons(
    canvas: &mut Canvas<'_>,
    look: Look,
    row: Rect,
    buttons: &[Button],
    hits: &mut Vec<(Rect, Does)>,
) -> u16 {
    let theme = look.theme;
    let mut used = 0;
    for button in buttons {
        let width = button.width();
        if used + width > row.width {
            break;
        }
        let area = Rect {
            x: row.x + used,
            width,
            height: 1,
            ..row
        };
        let (ground, key, name) = match button.fill {
            Some(hue) => {
                let filled = theme.filled(hue).add_modifier(Modifier::BOLD);
                (theme.filled(hue), filled, filled)
            }
            None if button.is_dim => (
                theme.ground(Hue::Surface),
                theme.fg(Hue::Dim),
                theme.fg(Hue::Dim),
            ),
            None if look.is_over(area) => (
                theme.ground(Hue::Hover),
                theme.bold(Hue::Yellow),
                theme.bold(Hue::Text),
            ),
            None => (
                theme.ground(Hue::Surface),
                theme.bold(Hue::Yellow),
                button
                    .hue
                    .map_or(theme.fg(Hue::Text), |hue| theme.bold(hue)),
            ),
        };
        canvas.fill(area, ground);
        canvas.put(area.x + 1, area.y, &button.label, key);
        let name_at = area.x + 1 + button.name_at();
        canvas.put(name_at, area.y, &button.name, name);
        hits.push((area, button.press.into()));
        used += width + 1;
    }
    used
}

/// The row at the end of a screen: what can be done now, and at the right the keys
/// that only move. Of `moves`, whose parts are separated by two spaces, the last
/// ones are left out if there is no room.
pub(crate) fn foot(
    canvas: &mut Canvas<'_>,
    look: Look,
    row: Rect,
    all: &[Button],
    moves: &str,
    hits: &mut Vec<(Rect, Does)>,
) {
    canvas.fill(row, look.theme.ground(Hue::Panel));
    let inner = Rect {
        x: row.x + 1,
        width: row.width.saturating_sub(2),
        ..row
    };
    let used = buttons(canvas, look, inner, all, hits);
    let room = inner.width.saturating_sub(used);
    let mut moves = moves;
    while columns(moves) > room {
        moves = moves.rsplit_once("  ").map_or("", |(before, _)| before);
    }
    let x = inner.right().saturating_sub(columns(moves));
    canvas.put(x, row.y, moves, look.theme.fg(Hue::Dim));
}

/// A frame with a title in its upper edge. The end of a title that is a path says
/// more than its beginning.
pub(crate) fn titled(
    canvas: &mut Canvas<'_>,
    area: Rect,
    border: &Border,
    line: Style,
    (title, style): (&str, Style),
) {
    canvas.frame(area, border, line);
    let room = usize::from(area.width).saturating_sub(6);
    if room > 0 && !title.is_empty() {
        let title = format!(" {} ", fit_end(title, room));
        canvas.put(area.x + 2, area.y, &title, style);
    }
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
/// for [`edge_hint`]. Empty if all of them are in view.
pub(crate) fn out_of_view(first: usize, room: usize, total: usize) -> String {
    let below = total.saturating_sub(first + room);
    if first + below == 0 {
        return String::new();
    }
    format!("↑ {first}  ↓ {below} more")
}

/// What is said at the right end of the lower edge of a frame, if it is not empty.
pub(crate) fn edge_hint(canvas: &mut Canvas<'_>, area: Rect, hint: &str, theme: Theme) {
    let wanted = columns(hint);
    if wanted > 0 && wanted.saturating_add(6) <= area.width && area.height > 0 {
        let x = area.right() - 4 - wanted;
        let style = theme.fg(Hue::Dim);
        canvas.put(x, area.bottom() - 1, &format!(" {hint} "), style);
    }
}

/// The background of a row that is chosen or under the pointer.
pub(crate) fn row_ground(canvas: &mut Canvas<'_>, look: Look, row: Rect, chosen: bool) {
    if chosen || look.is_over(row) {
        canvas.fill(row, look.theme.ground(Hue::Surface));
    }
}

/// What is said in `row`, at its left or its right end, in the color of what it means.
pub(crate) fn message(
    canvas: &mut Canvas<'_>,
    theme: Theme,
    row: Rect,
    (text, hue): (&str, Hue),
    at_the_right: bool,
) {
    let room = row.width.saturating_sub(2);
    let text = fit(text, usize::from(room));
    let before = if at_the_right {
        room.saturating_sub(columns(&text))
    } else {
        0
    };
    canvas.fill(row, theme.ground(Hue::Ground));
    canvas.put(row.x + 1 + before, row.y, &text, theme.bold(hue));
}

/// What closes a dialog.
const CROSS: &str = " ✕ ";

/// Draws the cross in the upper edge of `frame`. Returns where it is.
pub(crate) fn cross(canvas: &mut Canvas<'_>, look: Look, frame: Rect) -> Rect {
    let theme = look.theme;
    let area = Rect {
        x: frame.right().saturating_sub(5).max(frame.x),
        y: frame.y,
        width: 3,
        height: 1,
    };
    let (ground, style) = if look.is_over(area) {
        (theme.filled(Hue::Red), theme.filled(Hue::Red))
    } else {
        (theme.ground(Hue::Surface), theme.bold(Hue::Text))
    };
    canvas.fill(area, ground);
    canvas.put(area.x, area.y, CROSS, style);
    area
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
