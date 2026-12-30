//! The list in place of the board, where there is no room for its columns.

use std::time::SystemTime;

use nook_client::clock::Now;
use nook_protocol::board::{Board, Group};
use nook_protocol::task::Task;

use super::board::related;
use super::more;
use crate::app::App;
use crate::card::{age, fit_reason, standing, text_styles};
use crate::parts::{Button, columns, scrolled};
use crate::project_group::Card;
use crate::relations::{Relations, with_notes};
use crate::space::Spaces;
use crate::text::width;
use crate::theme::Hue;
use crate::ui::{Area as _, Does, Ui};
use crate::ui_settings::KeyAction;
use crate::{notice, talk};

use ratatui::layout::Rect;

/// The fewest columns that the issue leaves to the title in a row of the list.
const TITLE_BESIDE_ISSUE: usize = 8;

/// A row of the list.
enum Row {
    Heading(Group, usize),
    Task(Card),
}

pub(super) fn list(app: &mut App, board: &Board<Card>, ui: &mut Ui<'_>, mut area: Rect) {
    let theme = ui.theme();
    let dim = theme.fg(Hue::Dim);
    let has_keys = app.list_has_keys();
    area.take_top(1 + u16::from(notice::is_there(app)));
    area.take_bottom(ui.last_rows());
    ui.hits.push((area, Does::List));
    let mut rows = Vec::new();
    for group in Group::LIST {
        let cards = board.column(group);
        if !cards.is_empty() {
            rows.push(Row::Heading(group, cards.len()));
            rows.extend(cards.iter().map(|&card| Row::Task(card)));
        }
    }
    let total = rows.len();
    let height = usize::from(area.height);
    let visible = if total <= height {
        total
    } else {
        height.saturating_sub(1)
    };
    let selected = app.spaces.selected();
    let at = rows
        .iter()
        .position(|row| matches!(row, Row::Task(card) if selected == Some(*card)));
    let kept = at.map(|at| at..=at);
    let (_, scroll) = app.spaces.scrolls_mut();
    let mut first = scrolled(*scroll, kept, visible, total);
    // The heading of the group goes with its first task.
    if first > 0 && at == Some(first) && matches!(rows[first - 1], Row::Heading(..)) {
        first -= 1;
    }
    *scroll = first;

    let selected = selected.filter(|_| !has_keys);
    let on_the_board = app.spaces.on_the_board();
    let tasks = on_the_board.iter().flat_map(|space| space.live.tasks());
    let widths = widths(tasks, app.clock);
    let name_width = project_width(&app.spaces, area.width);
    let mut lines = area.rows();
    for (row, mut line) in rows.iter().skip(first).take(visible).zip(&mut lines) {
        match *row {
            Row::Heading(group, count) => {
                line.take_left(1);
                ui.put_next(&mut line, group.title(), theme.bold(Hue::of(group)));
                line.take_left(1);
                ui.put(line, &count.to_string(), dim);
            }
            Row::Task(card) => {
                let Some((space, overview)) = app.spaces.find(card) else {
                    continue;
                };
                ui.hits.push((line, Does::Task(card)));
                let relations = related(space, overview, selected);
                let named = (overview, (space.label.as_str(), name_width));
                let chosen = selected == Some(card);
                task_row(ui, line, named, chosen, relations, widths, app.now());
            }
        }
    }
    if visible < total
        && let Some(mut line) = lines.next()
    {
        let tasks = |rows: &[Row]| {
            let tasks = rows.iter().filter(|row| matches!(row, Row::Task(_)));
            tasks.count()
        };
        let (above, below) = (tasks(&rows[..first]), tasks(&rows[first + visible..]));
        line.take_left(1);
        ui.put(line, &more(above, below), dim);
    }
}

/// How wide the longest number and the longest age of `tasks` are.
pub(crate) fn widths<'a>(tasks: impl Iterator<Item = &'a Task>, now: SystemTime) -> (usize, usize) {
    tasks.fold((1, 2), |(id, longest), overview| {
        let number = width(&overview.id.to_string());
        let age = width(&age(overview.state_since, now));
        (id.max(number), longest.max(age))
    })
}

/// How wide the names of the projects are in a list of tasks that is `width` columns wide, or
/// 0 if all of them are of one project.
pub(crate) fn project_width(spaces: &Spaces, width: u16) -> u16 {
    let group = spaces.shown_group().map(|_| spaces.on_the_board());
    let names = group.into_iter().flatten().map(|it| columns(&it.label));
    names.max().unwrap_or(0).min(width / 6)
}

/// A task in the list, with the name of its project in a column of this width, if it has one.
fn task_row(
    ui: &mut Ui<'_>,
    area: Rect,
    (overview, (project, name_width)): (&Task, (&str, u16)),
    chosen: bool,
    relations: Relations,
    (id_width, age_width): (usize, usize),
    now: Now<'_>,
) {
    let theme = ui.theme();
    let (mark, hue) = standing(overview);
    let dim = theme.fg(Hue::Dim);
    let whole = usize::from(area.width);
    // Where the title begins.
    let names = if name_width > 0 { 3 + name_width } else { 0 };
    let start = 5 + id_width.max(3) + usize::from(names);
    let mut rest = area;
    ui.row_ground(area, chosen);
    // A task before or after the selected one says that in place of its age.
    let (age, age_style) = match relations.side {
        Some(side) => (side.word().to_owned(), theme.bold(Hue::Blue)),
        None => (age(overview.state_since, now.at), dim),
    };
    let age = format!("{age:>age_width$} ");
    if whole >= start + width(&age) + 5 {
        ui.put(rest.take_right(columns(&age)), &age, age_style);
    }
    let room = usize::from(rest.width).saturating_sub(start);
    let title_width = if room >= 30 {
        (whole * 52 / 100).saturating_sub(start)
    } else {
        room
    };
    let mut left = rest.take_left(u16::try_from(start + title_width).unwrap_or(u16::MAX));

    left.take_left(1);
    if chosen {
        ui.put(left, "▌", theme.fg(hue));
    }
    left.take_left(1);
    let mark = ui.look.motion.symbol(mark);
    ui.put_next(&mut left, mark, theme.bold(hue));
    left.take_left(1);
    let id = format!("{:>id_width$}", overview.id);
    ui.put_next(&mut left, &id, dim);
    // Without a name, it has no room, so nothing of it is drawn.
    ui.put(left.take_left(names), &format!(" · {project}"), dim);
    // The issue takes its room from the title of its row alone, so that the others
    // stay where they are. A line separates the two numbers, as on a card.
    let issue = overview.issue.as_ref();
    let ways = issue.map(|issue| {
        let short = format!("#{}", issue.number);
        [
            overview.by_label.then(|| format!("sync {short}")),
            Some(short),
        ]
    });
    let mut ways = ways.into_iter().flatten().flatten();
    let with_issue = ways.find(|it| 4 + width(it) + TITLE_BESIDE_ISSUE <= left.width.into());
    if let Some(issue) = with_issue {
        left.take_left(1);
        ui.put_next(&mut left, "─", theme.fg(Hue::Line));
        left.take_left(1);
        ui.put_next(&mut left, &issue, dim);
        left.take_left(1);
    } else {
        // A short number leaves its room empty.
        left.take_left(if id_width < 3 { 4 - columns(&id) } else { 1 });
    }
    let [title_style, reason_style] = text_styles(theme, overview, chosen);
    ui.put(left, &overview.title(), title_style);
    let right = rest.inset();
    let notes = relations.notes(overview);
    let reason = with_notes(notes, right.width.into(), |room| {
        fit_reason(overview, now, room, true)
    });
    ui.put(right, &reason, reason_style);
}

/// What can be done on the board.
pub(super) fn buttons_of(app: &App, board: &Board<Card>) -> Vec<Button> {
    let keys = app.settings.keys();
    let mut all = vec![Button::of(keys, KeyAction::Menu, "keys")];
    if !board.is_empty() {
        all.push(Button::of(keys, KeyAction::Open, "open"));
    }
    let searches = app.search.is_some();
    if searches {
        // In 80 columns the actions can take the rest of the row.
        all.push(Button::of(keys, KeyAction::NextMatch, "next match"));
    }
    if let Some(overview) = app.spaces.shown().selected_task() {
        all.extend(app.buttons_on_the_board(overview));
    } else {
        all.push(talk::on_the_board(keys));
    }
    if !searches {
        all.push(Button::of(keys, KeyAction::New, "new"));
    }
    if !board.is_empty() {
        all.push(Button::of(keys, KeyAction::Asked, "task"));
    }
    all
}
