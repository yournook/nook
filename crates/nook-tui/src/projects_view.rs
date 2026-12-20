//! Drawing the list of projects.

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

use crate::app::{App, Group, Link};
use crate::canvas::Canvas;
use crate::parts::{Button, Look, columns, row_ground};
use crate::projects::LIST_WIDTH;
use crate::space::Space;
use crate::text::{fit, width};
use crate::theme::{Hue, Theme};
use crate::view::more;

/// The rows above the first project: an empty one, the heading, and an empty one.
const ABOVE_PROJECTS: u16 = 3;

/// The rows that a project takes, and the empty one after them.
const PROJECT_ROWS: u16 = 2;

/// Where the number, and the name and the counts of a project begin.
const NUMBER_AT: u16 = 2;
const NAME_AT: u16 = 4;

/// What the last row says while the list has the keys, in the order of the
/// buttons.
pub(crate) fn buttons(app: &App) -> Vec<Button> {
    let add = Button::new(KeyCode::Char('n'), "n", "add");
    if app.spaces.is_empty() {
        return vec![add, Button::new(KeyCode::Char(' '), "space", "keys")];
    }
    let mut all = vec![
        Button::new(KeyCode::Enter, "enter", "go to the board"),
        add,
        Button::new(KeyCode::Char('e'), "e", "edit"),
        Button::new(KeyCode::Char('D'), "D", "remove"),
        Button::new(KeyCode::Esc, "esc", "back"),
    ];
    if app.is_docked() {
        all.push(Button::new(KeyCode::Char('b'), "b", "hide"));
    }
    all
}

/// What stands at the right of those buttons.
pub(crate) fn moves(app: &App) -> &'static str {
    if app.spaces.is_empty() {
        ""
    } else {
        "j k choose a project"
    }
}

/// How many projects are shown, and from which one, so that the shown project is
/// among them. `room` is the number of rows for projects.
fn window(total: usize, room: usize, shown: usize, scroll: usize) -> (usize, usize) {
    if total == 0 {
        return (0, 0);
    }
    // Each project takes three rows, but the last one needs no empty row after it.
    let visible = if total <= (room + 1) / 3 {
        total
    } else {
        // The row that says how many are not shown takes one.
        (room / 3).max(1)
    };
    let mut first = scroll.min(total - visible);
    if shown < first {
        first = shown;
    } else if shown >= first + visible {
        first = shown + 1 - visible;
    }
    (first, visible)
}

/// Draws the list in the rows of `area` between the first and the last one, and
/// notes where its projects are for the mouse.
pub(crate) fn draw(app: &mut App, canvas: &mut Canvas<'_>, area: Rect, look: Look) {
    let theme = look.theme;
    let has_keys = app.list_has_keys();
    let list = Rect {
        y: area.y + 1,
        width: LIST_WIDTH.min(area.width),
        height: area.height.saturating_sub(2),
        ..area
    };
    if list.width < 2 || list.height == 0 {
        return;
    }
    let ground = if app.is_docked() {
        Hue::Ground
    } else {
        Hue::Panel
    };
    canvas.fill(list, theme.ground(ground));
    let rule = if has_keys {
        theme.bold(Hue::Yellow)
    } else {
        theme.fg(Hue::Line)
    };
    for y in list.y..list.bottom() {
        canvas.put(list.right() - 1, y, "│", rule);
    }
    let mut canvas = canvas.within(list);
    let heading = (list.x + NUMBER_AT, list.y + 1);
    canvas.put(heading.0, heading.1, "Projects", theme.bold(Hue::Mauve));
    let add_row = list.bottom() - 1;
    canvas.put(
        list.x + NUMBER_AT,
        add_row,
        "+ add a project",
        theme.fg(Hue::Dim),
    );
    app.hits.projects.add = Some(Rect {
        y: add_row,
        width: list.width - 1,
        height: 1,
        ..list
    });

    let top = list.y + ABOVE_PROJECTS;
    let room = usize::from(add_row.saturating_sub(top));
    let total = app.spaces.len();
    let (first, visible) = window(total, room, app.spaces.position(), app.projects.scroll);
    app.projects.scroll = first;
    let mut hits = Vec::new();
    let place = Rect {
        y: top,
        height: add_row.saturating_sub(top),
        ..list
    };
    let mut canvas = canvas.within(place);
    let projects = app.spaces.iter().enumerate().skip(first).take(visible);
    for (index, (at, space)) in projects.enumerate() {
        let down = u16::try_from(index * usize::from(PROJECT_ROWS + 1)).unwrap_or(u16::MAX);
        let row = Rect {
            y: top.saturating_add(down),
            width: LIST_WIDTH - 1,
            height: PROJECT_ROWS,
            ..list
        };
        let is_shown = at == app.spaces.position();
        row_ground(&mut canvas, look, row, is_shown);
        project(
            &mut canvas,
            look,
            row,
            (at + 1, space),
            (is_shown, has_keys),
        );
        hits.push((row.intersection(place), space.project.clone()));
    }
    if visible < total {
        let (above, below) = (first, total - first - visible);
        let text = fit(&more(above, below), usize::from(LIST_WIDTH - 1 - NUMBER_AT));
        canvas.put(list.x + NUMBER_AT, add_row - 1, &text, theme.fg(Hue::Dim));
    }
    app.hits.projects.area = Some(list);
    app.hits.projects.rows = hits;
}

/// The two rows of a project. `is_shown` and `has_keys` say how its row is marked.
fn project(
    canvas: &mut Canvas<'_>,
    look: Look,
    row: Rect,
    (number, space): (usize, &Space),
    (is_shown, has_keys): (bool, bool),
) {
    let theme = look.theme;
    let (x, y) = (row.x, row.y);
    if is_shown {
        let bar = if has_keys {
            theme.bold(Hue::Yellow)
        } else {
            theme.fg(Hue::Dim)
        };
        canvas.put(x, y, "▌", bar);
        canvas.put(x, y + 1, "▌", bar);
    }
    if space.is_marked {
        canvas.put(x + 1, y, "●", theme.bold(Hue::Yellow));
    }
    if number < 10 {
        canvas.put(x + NUMBER_AT, y, &number.to_string(), theme.fg(Hue::Dim));
    }
    // A project that lost its connection keeps its last counts, and says so with
    // a mark after its name.
    let is_stale =
        matches!(space.link, Link::Lost(_) | Link::OtherVersion) && !space.counts().is_zero();
    let room = usize::from(row.width).saturating_sub(usize::from(NAME_AT));
    let room = room.saturating_sub(if is_stale { 2 } else { 0 });
    let style = if is_shown {
        theme.bold(Hue::Text)
    } else {
        theme.fg(Hue::Text)
    };
    let used = canvas.put(x + NAME_AT, y, &fit(&space.label, room), style);
    if is_stale {
        let at = x + NAME_AT + used + 1;
        canvas.put(at, y, "!", theme.bold(Hue::Red));
    }
    let counts = Rect {
        x: x + NAME_AT,
        y: y + 1,
        width: row.width.saturating_sub(NAME_AT),
        height: 1,
    };
    say_counts(canvas, theme, counts, space);
}

/// How many tasks of a project are in each group, or why it cannot say.
fn say_counts(canvas: &mut Canvas<'_>, theme: Theme, area: Rect, space: &Space) {
    let counts = space.counts();
    let dim = theme.fg(Hue::Dim);
    let has_counts = !counts.is_zero();
    let text = match &space.link {
        Link::Connecting => Some(("connecting…", dim)),
        Link::Lost(_) | Link::OtherVersion if !has_counts => {
            Some(("connection lost", theme.fg(Hue::Red)))
        }
        Link::Live if !has_counts => Some(("no open tasks", dim)),
        _ => None,
    };
    if let Some((text, style)) = text {
        canvas.put(area.x, area.y, &fit(text, usize::from(area.width)), style);
        return;
    }
    let parts: Vec<(Group, String)> = Group::LIST
        .into_iter()
        .filter(|&group| counts.of_group(group) > 0)
        .map(|group| (group, format!("{}{}", mark(group), counts.of_group(group))))
        .collect();
    let wanted = |gap: usize| {
        let widths = parts.iter().map(|(_, text)| width(text));
        widths.sum::<usize>() + gap * parts.len().saturating_sub(1)
    };
    let gap: u16 = if wanted(2) <= usize::from(area.width) {
        2
    } else {
        1
    };
    let mut x = area.x;
    for (group, text) in &parts {
        let used = columns(text);
        if x + used > area.right() {
            break;
        }
        if *group == Group::NeedsYou {
            let filled = theme.filled(Hue::Yellow).add_modifier(Modifier::BOLD);
            // One cell of padding on each side, if both are free.
            if gap == 2 && x + used < area.right() {
                canvas.put(x - 1, area.y, " ", filled);
                canvas.put(x + used, area.y, " ", filled);
            }
            canvas.put(x, area.y, text, filled);
        } else {
            canvas.put(x, area.y, text, theme.fg(group.hue()));
        }
        x += used + gap;
    }
}

/// The mark of the tasks of a group.
fn mark(group: Group) -> &'static str {
    match group {
        Group::NeedsYou => "?",
        Group::Working => "▸",
        Group::Queued => "·",
        Group::Ready => "✓",
    }
}
