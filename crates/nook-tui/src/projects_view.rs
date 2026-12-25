//! Drawing the list of projects.

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

use crate::app::{App, Group, Link};
use crate::canvas::Canvas;
use crate::machine::Machine;
use crate::parts::{Button, columns, scrolled};
use crate::projects::LIST_WIDTH;
use crate::space::Space;
use crate::text::{fit, width};
use crate::theme::{Hue, Theme};
use crate::ui::{Area, Does, Ui};
use crate::view::more;

/// The rows above the first project: one that is empty or names another machine, the heading,
/// and an empty one.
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
    let stops = match app.spaces.shown().live.stop() {
        Some(_) => "start",
        None => "stop",
    };
    let mut all = vec![
        Button::new(KeyCode::Enter, "enter", "go to the board"),
        add,
        Button::new(KeyCode::Char('e'), "e", "edit"),
        Button::new(KeyCode::Char('s'), "s", stops),
        Button::new(KeyCode::Char('D'), "D", "remove"),
        Button::new(KeyCode::Esc, "esc", "back"),
    ];
    if app.is_docked() {
        all.push(Button::new(KeyCode::Char('b'), "b", "hide"));
    }
    all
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
    let first = scrolled(scroll, Some(shown..=shown), visible, total);
    (first, visible)
}

/// Draws the list in the rows of `area` between the first and the last one.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, area: Rect) {
    let theme = ui.theme();
    let dim = theme.fg(Hue::Dim);
    let has_keys = app.list_has_keys();
    let mut below_head = area;
    below_head.take_top(1);
    below_head.take_bottom(1);
    let mut list = below_head.take_left(LIST_WIDTH);
    if list.width < 2 || list.height == 0 {
        return;
    }
    let ground = if app.is_docked() {
        Hue::Ground
    } else {
        Hue::Panel
    };
    ui.fill(list, ground);
    ui.hits.push((list, Does::Projects));
    let rule = if has_keys {
        theme.bold(Hue::Yellow)
    } else {
        theme.fg(Hue::Line)
    };
    for row in list.take_right(1).rows() {
        ui.put(row, "│", rule);
    }
    let mut add = list.take_bottom(1);
    ui.hits.push((add, Does::AddProject));
    add.take_left(NUMBER_AT);
    ui.put(add, "+ add a project", dim);
    let mut above = list.take_top(ABOVE_PROJECTS);
    above.take_left(NUMBER_AT);
    if let Some(machine) = app.machine.name() {
        ui.put(above.row(0), &machine, theme.bold(Hue::Blue));
    }
    ui.put(above.row(1), "Projects", theme.bold(Hue::Mauve));

    let room = usize::from(list.height);
    let total = app.spaces.len();
    let (first, visible) = window(total, room, app.spaces.position(), app.projects.scroll);
    app.projects.scroll = first;
    let mut ui = ui.within(list);
    let mut y = list.y;
    for (at, space) in app.spaces.iter().enumerate().skip(first).take(visible) {
        let row = Rect {
            y,
            height: PROJECT_ROWS,
            ..list
        };
        let shows = Does::Project(space.project.clone());
        ui.hits.push((row.intersection(list), shows));
        let is_shown = at == app.spaces.position();
        ui.row_ground(row, is_shown);
        let marks = (is_shown, has_keys);
        project(&mut ui, row, (at + 1, space), marks, &app.machine);
        y += PROJECT_ROWS + 1;
    }
    if visible < total {
        let mut hint = list.take_bottom(1);
        hint.take_left(NUMBER_AT);
        ui.put(hint, &more(first, total - first - visible), dim);
    }
}

/// The two rows of a project. `is_shown` and `has_keys` say how its row is marked.
fn project(
    ui: &mut Ui<'_>,
    row: Rect,
    (number, space): (usize, &Space),
    (is_shown, has_keys): (bool, bool),
    machine: &Machine,
) {
    let theme = ui.theme();
    let canvas = &mut ui.canvas;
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
    // a mark after its name. A stopped one has a mark there too.
    let is_stale =
        !matches!(space.link, Link::Connecting | Link::Live) && !space.counts().is_zero();
    let marks = [
        (is_stale, "!", Hue::Red),
        (space.live.stop().is_some(), "■", Hue::Yellow),
    ];
    let marks = marks.into_iter().filter(|&(is_so, ..)| is_so);
    let room = usize::from(row.width).saturating_sub(usize::from(NAME_AT));
    let room = room.saturating_sub(2 * marks.clone().count());
    let style = if is_shown {
        theme.bold(Hue::Text)
    } else {
        theme.fg(Hue::Text)
    };
    let mut at = x + NAME_AT;
    at += canvas.put(at, y, &fit(&space.label, room), style);
    for (_, mark, hue) in marks {
        at += 1 + canvas.put(at + 1, y, mark, theme.bold(hue));
    }
    let counts = Rect {
        x: x + NAME_AT,
        y: y + 1,
        width: row.width.saturating_sub(NAME_AT),
        height: 1,
    };
    say_counts(canvas, theme, counts, space, machine);
}

/// How many tasks of a project are in each group, or why it cannot say.
fn say_counts(canvas: &mut Canvas<'_>, theme: Theme, area: Rect, space: &Space, machine: &Machine) {
    let counts = space.counts();
    let dim = theme.fg(Hue::Dim);
    let has_counts = !counts.is_zero();
    let text = match &space.link {
        Link::Connecting => Some(("connecting…", dim)),
        Link::Lost(_) | Link::OtherVersion if !has_counts => {
            Some(("connection lost", theme.fg(Hue::Red)))
        }
        Link::Refused(_) if !has_counts => Some((machine.not_followed(), theme.fg(Hue::Red))),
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
