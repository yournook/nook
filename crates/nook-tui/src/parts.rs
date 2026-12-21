//! The parts that every screen is built from, as `docs/terminal-ui-design.md`
//! describes them: rows, buttons, boxes, and chosen rows.

use std::borrow::Cow;
use std::ops::RangeInclusive;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};

use crate::canvas::{Border, Canvas};
use crate::motion::Motion;
use crate::text::{fit, fit_end, width};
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
}

impl Look {
    pub(crate) fn is_over(self, area: Rect) -> bool {
        self.pointer.is_some_and(|pointer| area.contains(pointer))
    }
}

/// Something that can be done now. A click on it is the same as its key.
#[derive(Debug, Clone)]
pub(crate) struct Button {
    key: KeyEvent,
    /// How the key is called.
    label: &'static str,
    /// What it does.
    name: Cow<'static, str>,
    /// The color that fills it, if it is a main button.
    fill: Option<Hue>,
    /// Whether its key only says why it cannot be done now. Its name says so too.
    is_dim: bool,
}

impl Button {
    pub(crate) fn new(
        key: impl Into<KeyEvent>,
        label: &'static str,
        name: impl Into<Cow<'static, str>>,
    ) -> Self {
        let name = name.into();
        Self {
            key: key.into(),
            label,
            name,
            fill: None,
            is_dim: false,
        }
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

    fn width(&self) -> u16 {
        columns(self.label) + columns(&self.name) + 3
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
                theme.fg(Hue::Text),
            ),
        };
        canvas.fill(area, ground);
        let label = canvas.put(area.x + 1, area.y, button.label, key);
        canvas.put(area.x + 2 + label, area.y, &button.name, name);
        hits.push((area, Does::Key(button.key)));
        used += width + 1;
    }
    used
}

/// The same at the right end of `row`, with one empty cell after the last.
/// Returns the columns that are left for something else.
pub(crate) fn buttons_at_the_right(
    canvas: &mut Canvas<'_>,
    look: Look,
    row: Rect,
    all: &[Button],
    hits: &mut Vec<(Rect, Does)>,
) -> u16 {
    let wanted: u16 = all.iter().map(|button| button.width() + 1).sum();
    let left = row.width.saturating_sub(wanted);
    let area = Rect {
        x: row.x + left,
        width: row.width - left,
        ..row
    };
    buttons(canvas, look, area, all, hits);
    left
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

/// What is said at the right end of the lower edge of a frame.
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

/// Draws the cross as [`cross`] does, for the window on top, and before it the button of the
/// help, for a frame that covers the first row of the screen.
pub(crate) fn help_and_cross(
    canvas: &mut Canvas<'_>,
    look: Look,
    frame: Rect,
    hits: &mut Vec<(Rect, Does)>,
) -> Rect {
    let cross = cross(canvas, look, frame);
    hits.push((cross, Does::Close));
    let Some(x) = cross.x.checked_sub(4).filter(|&x| x > frame.x) else {
        return cross;
    };
    let area = Rect { x, ..cross };
    let ground = if look.is_over(area) {
        Hue::Hover
    } else {
        Hue::Surface
    };
    canvas.fill(area, look.theme.ground(ground));
    canvas.put(area.x, area.y, " ? ", look.theme.bold(Hue::Yellow));
    hits.push((area, Does::Key(KeyCode::Char('?').into())));
    cross
}
