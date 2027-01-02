use std::ops::Range;
use std::time::SystemTime;

use nook_client::clock::Now;
use nook_protocol::board::Group;
use nook_words::say;

use crate::app::{App, Link};
use crate::canvas::Canvas;
use crate::machine::Machine;
use crate::parts::{Button, columns};
use crate::project_group::{Entry, EntryRow};
use crate::projects::LIST_WIDTH;
use crate::space::{Counts, Space};
use crate::text::{fit, width};
use crate::theme::{Hue, Theme};
use crate::ui::{Area, Does, Ui};
use crate::view::more;
use nook_client::ui_settings::{KeyAction, Window};

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

/// The rows above the first project: one that is empty or names another machine, the heading,
/// and an empty one.
const ABOVE_PROJECTS: u16 = 3;

/// Without the empty one after them. A stopped project has another.
const PROJECT_ROWS: u16 = 2;

const NUMBER_AT: u16 = 2;
const NAME_AT: u16 = 4;

const NAME_AT_WITH_GROUPS: u16 = 5;
const MEMBER_AT: u16 = 4;
const MEMBER_NAME_AT: u16 = 7;

pub(crate) fn buttons(app: &App) -> Vec<Button> {
    let keys = &app.settings.keys().on(Window::Projects);
    let add = Button::of(keys, KeyAction::AddProject, say!("Add"));
    if app.spaces.is_empty() {
        return vec![add, Button::of(keys, KeyAction::Menu, say!("Keys"))];
    }
    let edit = Button::of(keys, KeyAction::EditProject, say!("Edit"));
    let next = if let Some(group) = app.spaces.shown_group() {
        let folds = if app.spaces.is_open(group) {
            say!("Fold")
        } else {
            say!("Unfold")
        };
        Button::of(keys, KeyAction::Fold, folds)
    } else {
        let stops = match app.spaces.shown().live.stop() {
            Some(_) => say!("Start", as "a project"),
            None => say!("Stop", as "a project"),
        };
        Button::of(keys, KeyAction::StopProject, stops)
    };
    let mut all = vec![
        Button::of(keys, KeyAction::Open, say!("Board")),
        Button::of(keys, KeyAction::Talk, say!("Lead")),
        add,
        edit,
        next,
    ];
    all.extend([
        Button::of(keys, KeyAction::RemoveProject, say!("Remove")),
        Button::new(KeyCode::Esc, "esc", say!("Back")),
    ]);
    if app.is_docked() {
        all.push(Button::of(keys, KeyAction::SwitchList, say!("Hide")));
    }
    all
}

/// The `shown` one is always among them. The list moves as little as it can from `scroll`.
fn window(heights: &[u16], room: u16, shown: usize, scroll: usize) -> Range<usize> {
    let rows = |of: Range<usize>| heights[of].iter().map(|height| height + 1).sum::<u16>();
    // The last one needs no empty row after it.
    if rows(0..heights.len()) <= room + 1 {
        return 0..heights.len();
    }
    // A row says how many are not shown.
    let fits = |of: Range<usize>| rows(of) <= room;
    // If not even the last of them fits, this is `end`, and the shown one is the first below.
    let first_before = |end: usize| (0..end).find(|&first| fits(first..end)).unwrap_or(end);
    let first = scroll
        .min(first_before(heights.len()))
        .max(first_before(shown + 1))
        .min(shown);
    let mut ends = first + 1..=heights.len();
    let end = ends.rfind(|&end| fits(first..end)).unwrap_or(first + 1);
    first..end
}

fn stopped(app: &App, entry: &Entry) -> Option<SystemTime> {
    match entry {
        Entry::Project(name) => Some(app.spaces.by_project(name)?.live.stop()?.at),
        Entry::Group(_) => None,
    }
}

pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, area: Rect) {
    let theme = ui.theme();
    let dim = theme.fg(Hue::Dim);
    let has_keys = app.list_has_keys();
    let mut below_head = area;
    below_head.take_top(1);
    // Without hints, no row is below both the list and the board.
    below_head.take_bottom(ui.last_rows() - 1);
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
    ui.put(
        add,
        &format!("+ {}", say!("Add a project", as "in the list of projects")),
        dim,
    );
    let mut above = list.take_top(ABOVE_PROJECTS);
    above.take_left(NUMBER_AT);
    if let Some(machine) = app.machine().name() {
        ui.put(above.row(0), &machine, theme.bold(Hue::Blue));
    }
    ui.put(above.row(1), say!("Projects"), theme.bold(Hue::Mauve));

    let rows = app.spaces.rows();
    let shown = app.spaces.shown_entry();
    let shown_at = rows.iter().position(|row| row.entry == shown);
    let scroll = app.projects.scroll;
    let height = |row: &EntryRow| PROJECT_ROWS + u16::from(stopped(app, &row.entry).is_some());
    let heights: Vec<u16> = rows.iter().map(height).collect();
    let visible = window(&heights, list.height, shown_at.unwrap_or(0), scroll);
    app.projects.scroll = visible.start;
    let mut ui = ui.within(list);
    let mut y = list.y;
    let is_lit = |row: &EntryRow| {
        row.entry == shown || row.is_member && app.spaces.shown_group_has(&row.entry)
    };
    for at in visible.clone() {
        let (entry, height) = (&rows[at], heights[at]);
        let row = Rect { y, height, ..list };
        let does = Does::Show(entry.entry.clone());
        ui.hits.push((row.intersection(list), does));
        let is_shown = is_lit(entry);
        ui.row_ground(row, is_shown);
        let goes_on = is_shown && at + 1 < visible.end && is_lit(&rows[at + 1]);
        if goes_on {
            let gap = Rect {
                y: y + height,
                height: 1,
                ..list
            };
            ui.row_ground(gap, true);
        }
        if is_shown {
            let bar = if has_keys {
                theme.bold(Hue::Yellow)
            } else {
                theme.fg(Hue::Dim)
            };
            for y in y..y + height + u16::from(goes_on) {
                ui.canvas.put(list.x, y, "▌", bar);
            }
        }
        draw_entry(app, &mut ui, row, entry, is_shown);
        y += height + 1;
    }
    // A single project can need every row for itself, and what it says matters more.
    let has_room = y <= list.bottom();
    if visible.len() < rows.len() && has_room {
        let mut hint = list.take_bottom(1);
        hint.take_left(NUMBER_AT);
        let below = rows.len() - visible.end;
        ui.put(hint, &more(visible.start, below), dim);
    }
}

fn draw_entry(app: &App, ui: &mut Ui<'_>, row: Rect, entry: &EntryRow, is_shown: bool) {
    let theme = ui.theme();
    let spaces = app.spaces.spaces_of(&entry.entry);
    let Some(space) = spaces.first() else {
        return;
    };
    let group = match &entry.entry {
        Entry::Group(id) => app.spaces.group(id),
        Entry::Project(_) => None,
    };
    let is_open = group.is_some_and(|group| app.spaces.is_open(group));
    let has_groups = !app.spaces.groups().is_empty();
    let (number_at, name_at) = match (has_groups, entry.is_member) {
        (false, _) => (NUMBER_AT, NAME_AT),
        (true, false) => (NUMBER_AT, NAME_AT_WITH_GROUPS),
        (true, true) => (MEMBER_AT, MEMBER_NAME_AT),
    };
    let (x, y) = (row.x, row.y);
    if !is_open && spaces.iter().any(|space| space.is_marked) {
        let mark = theme.bold(Hue::Yellow);
        ui.canvas.put(x + number_at - 1, y, "●", mark);
    }
    if let Some(number) = entry.number {
        let dim = theme.fg(Hue::Dim);
        ui.canvas.put(x + number_at, y, &number.to_string(), dim);
    }
    // A project that lost its connection keeps its last counts.
    let is_stale = |space: &&Space| {
        !matches!(space.link, Link::Connecting | Link::Live) && !space.counts().is_zero()
    };
    let is_stopped = |space: &&Space| space.live.stop().is_some();
    let marks = [
        (!is_open && spaces.iter().any(is_stale), "!", Hue::Red),
        (!is_open && spaces.iter().any(is_stopped), "■", Hue::Yellow),
        // A group has no clone.
        (group.is_none() && space.live.has_terminal(), ">", Hue::Blue),
    ];
    let marks = marks.into_iter().filter(|&(is_so, ..)| is_so);
    let marks_width = 2 * (marks.clone().count() + usize::from(group.is_some()));
    let room = usize::from(row.width.saturating_sub(name_at)).saturating_sub(marks_width);
    let style = theme.marked(Hue::Text, is_shown);
    let name = group.map_or_else(|| space.label.clone(), |group| group.name.to_string());
    let mut at = x + name_at;
    at += ui.canvas.put(at, y, &fit(&name, room), style);
    if let Some(group) = group {
        let area = Rect {
            x: at,
            y,
            width: 3.min(row.right().saturating_sub(at)),
            height: 1,
        };
        let style = if ui.look.is_over(area) {
            theme.bold(Hue::Yellow)
        } else {
            theme.fg(Hue::Dim)
        };
        let mark = if is_open { "▾" } else { "▸" };
        at += 1 + ui.canvas.put(at + 1, y, mark, style);
        ui.hits.push((area, Does::Fold(group.id.clone())));
    }
    for (_, mark, hue) in marks {
        at += 1 + ui.canvas.put(at + 1, y, mark, theme.bold(hue));
    }
    // A number of a member is wide, so that its counts would touch the rule.
    let free = u16::from(entry.is_member);
    if let Some(at) = stopped(app, &entry.entry) {
        let now = Now {
            at: app.clock,
            zone: &app.zone,
        };
        let since = now.roughly(at).unwrap_or_default();
        let said = say!("Stopped {since}", since);
        // The day of a member is a column wider than its counts may be.
        let last = row.right().saturating_sub(columns(&said) + free);
        let x = last.min(x + name_at);
        ui.canvas.put(x, y + 1, &said, theme.fg(Hue::Yellow));
    }
    let area = Rect {
        x: x + name_at,
        y: row.bottom().saturating_sub(1),
        width: row.width.saturating_sub(name_at + free),
        height: 1,
    };
    let counts = app.spaces.counts_of(&entry.entry);
    let links = spaces.iter().map(|space| &space.link);
    let mut wrong = links.filter(|link| !matches!(link, Link::Live) && counts.is_zero());
    let link = match group {
        Some(_) => wrong.next().unwrap_or(&Link::Live),
        None => &space.link,
    };
    let machine = &app.machines[space.project.machine].machine;
    say_counts(&mut ui.canvas, theme, area, (counts, link), machine);
}

fn say_counts(
    canvas: &mut Canvas<'_>,
    theme: Theme,
    area: Rect,
    (counts, link): (Counts, &Link),
    machine: &Machine,
) {
    let dim = theme.fg(Hue::Dim);
    let has_counts = !counts.is_zero();
    let text = match link {
        Link::Connecting => Some((say!("Connecting…"), dim)),
        Link::Lost(_) | Link::OtherVersion if !has_counts => {
            Some((say!("Connection lost"), theme.fg(Hue::Red)))
        }
        Link::Refused(_) if !has_counts => Some((machine.not_followed(), theme.fg(Hue::Red))),
        Link::Live if !has_counts => Some((say!("No open tasks"), dim)),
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
            if gap == 2 && x + used < area.right() {
                canvas.put(x - 1, area.y, " ", filled);
                canvas.put(x + used, area.y, " ", filled);
            }
            canvas.put(x, area.y, text, filled);
        } else {
            canvas.put(x, area.y, text, theme.fg(Hue::of(*group)));
        }
        x += used + gap;
    }
}

fn mark(group: Group) -> &'static str {
    match group {
        Group::NeedsYou => "?",
        Group::Working => "▸",
        Group::Queued => "·",
        Group::Ready => "✓",
    }
}

#[cfg(test)]
mod tests;
