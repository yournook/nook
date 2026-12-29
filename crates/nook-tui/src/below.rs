//! What the box below the board says of a task that needs the user: `look at` with the reasons, and
//! `then` in its upper line with what goes on. Both are those of the details.

use ratatui::layout::Rect;

use crate::canvas::THIN;
use crate::details::{Item, LOOK_AT};
use crate::parts::columns;
use crate::text::{fit, wrap_between_words};
use crate::theme::Hue;
use crate::then::Then;
use crate::ui::{Area, Ui};

/// The most columns for what one of several reasons is about.
const ABOUT_WIDTH: usize = 34;

/// What the title keeps if `then` needs its room: the number of the task and a few words.
const TITLE_KEEPS: u16 = 24;

/// Draws the frame with `heading`, and with `then` at the right of its upper line. Its keys can be
/// clicked if the board `has_the_keys`. Returns what is inside.
pub(crate) fn frame(
    ui: &mut Ui<'_>,
    area: Rect,
    (heading, hue): (&str, Hue),
    then: Option<&Then<'_>>,
    has_the_keys: bool,
) -> Rect {
    let mut room = area.width.saturating_sub(6);
    let title = columns(&fit(heading, room.into()));
    // An empty cell is at each side of `then`, and the line goes on for one before it.
    let for_then = room.saturating_sub(title.min(TITLE_KEEPS) + 3);
    let width = then.map_or(0, |then| then.whole_width(for_then));
    if width > 0 {
        room -= width + 3;
    }
    let line = ui.theme().fg(hue);
    let title = fit(heading, room.into());
    let inside = ui.titled(area, (&THIN, line), (&title, hue));
    if let Some(then) = then.filter(|_| width > 0) {
        let mut row = area.row(0);
        row.take_right(2);
        let row = row.take_right(width + 2);
        ui.fill(row, Hue::Panel);
        let before = ui.hits.len();
        let mut ui = ui.within(row);
        ui.look.pointer = ui.look.pointer.filter(|_| has_the_keys);
        then.draw_whole(&mut ui, row.inset());
        if !has_the_keys {
            ui.hits.truncate(before);
        }
    }
    inside
}

/// Draws `look at` and the `reasons` in the two rows of `area`, each with whether it was seen. A
/// single one has all of the room. If there are more than fit, `…` is at the end. What has to be known
/// `first` is before them, in no more than half of the room.
pub(crate) fn look_at(ui: &mut Ui<'_>, mut area: Rect, reasons: &[(Item, bool)], first: &str) {
    let label = area.take_left(columns(LOOK_AT) + 2);
    ui.put(label, LOOK_AT, ui.theme().bold(Hue::Yellow));
    if !first.is_empty() {
        let first = fit(first, usize::from(area.width / 2));
        let at = area.take_left(columns(&first));
        ui.put(at, &first, ui.theme().fg(Hue::Text));
        area.take_left(2);
    }
    match reasons {
        [(item, was_seen)] => single(ui, area, item, *was_seen),
        _ => several(ui, area, reasons),
    }
}

/// One reason, whose text goes on in the second row. A path that does not fit beside the name is
/// whole there, or has its end.
fn single(ui: &mut Ui<'_>, area: Rect, item: &Item, was_seen: bool) {
    let theme = ui.theme();
    let mut first = area.row(0);
    put_mark(ui, &mut first, was_seen);
    let room = usize::from(first.width);
    let rows = if item.goes_on_in_a_second_row() { 2 } else { 1 };
    let text = format!("{} {}", item.text, item.about_within(rows * room));
    let lines = wrap_between_words(text.trim_end(), room, 2);
    let mut lines = lines.iter().map(String::as_str);
    let line = lines.next().unwrap_or_default();
    // The name is only longer than the row in a very narrow one.
    let (name, about) = match line.strip_prefix(&item.text) {
        Some(about) => (item.text.as_str(), about),
        None => (line, ""),
    };
    ui.put_linked(
        &mut first,
        name,
        theme.bold(Hue::Text),
        item.number.as_ref(),
    );
    ui.put(first, about, theme.fg(Hue::Dim));
    let mut second = area.row(1);
    second.take_left(2);
    ui.put(second, lines.next().unwrap_or_default(), theme.fg(Hue::Dim));
}

/// The reasons one after the other, as far as two rows have room for them.
fn several(ui: &mut Ui<'_>, mut area: Rect, reasons: &[(Item, bool)]) {
    let theme = ui.theme();
    let mut more = area.take_right(2);
    more.take_left(1);
    let mut below = Some(area.row(1));
    let mut row = area.row(0);
    for (item, was_seen) in reasons {
        let room = usize::from(area.width).saturating_sub(2);
        let name = fit(&item.text, room);
        let left = room.saturating_sub(usize::from(columns(&name)) + 1);
        let about = item.about_within(left.min(ABOUT_WIDTH));
        let gap = u16::from(!about.is_empty());
        if row.width < 2 + columns(&name) + gap + columns(&about) {
            let Some(next) = below.take() else {
                ui.put(more.row(1), "…", theme.fg(Hue::Dim));
                return;
            };
            row = next;
        }
        put_mark(ui, &mut row, *was_seen);
        ui.put_linked(&mut row, &name, theme.bold(Hue::Text), item.number.as_ref());
        row.take_left(gap);
        ui.put_next(&mut row, &about, theme.fg(Hue::Dim));
        row.take_left(3);
    }
}

/// The mark of a reason as in the details, and an empty cell.
fn put_mark(ui: &mut Ui<'_>, row: &mut Rect, was_seen: bool) {
    let (mark, hue) = if was_seen {
        ("○", Hue::Dim)
    } else {
        ("●", Hue::Yellow)
    };
    let style = ui.theme().fg(hue);
    ui.put_next(row, mark, style);
    row.take_left(1);
}

#[cfg(test)]
mod tests;
