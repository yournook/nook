//! Drawing the rows of a dialog that say when a task starts, and the list of the tasks that
//! it can wait for.

use nook_core::task::{Task, TaskId};
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::App;
use crate::canvas::Canvas;
use crate::card::title;
use crate::form::{Form, Purpose};
use crate::form_view::{WIDTH, centered, draw_chip, field};
use crate::parts::{
    Button, Look, buttons, columns, edge_hint, error_below_list, row_ground, scrolled,
};
use crate::schedule::{PRIORITIES, state_said};
use crate::text::fit;
use crate::theme::{Hue, Theme};
use crate::ui::{Does, Ui};

/// How tall the list is, and how many of its rows are not for tasks.
const HEIGHT: u16 = 19;
const OTHER_ROWS: u16 = 7;

/// How wide the longest state is.
const STATE_WIDTH: u16 = 12;

/// What the dialog that changes a task says above its rows.
pub(crate) fn says(app: &App, form: &Form, theme: Theme) -> Vec<(String, Style)> {
    let given_up = app.given_up(form).into_iter().map(|(earlier, state)| {
        let why = format!("Task {earlier} was {state}, so this one never starts.");
        (why, theme.bold(Hue::Yellow))
    });
    let rules = [
        "It starts once the tasks below are done.",
        "The highest priority starts first.",
        "",
    ];
    let rules = rules.map(|line| (line.to_owned(), theme.fg(Hue::Text)));
    given_up.chain(rules).collect()
}

/// The priorities to choose from, which fit into every dialog.
pub(crate) fn priorities(
    form: &Form,
    canvas: &mut Canvas<'_>,
    look: Look,
    area: Rect,
    hits: &mut Vec<(Rect, Does)>,
) {
    let mut x = area.x;
    for priority in PRIORITIES {
        let chip = format!(" {priority} ");
        let chip_area = Rect {
            x,
            width: columns(&chip),
            ..area
        };
        let is_marked = priority == form.schedule.priority;
        draw_chip(canvas, look, chip_area, &chip, is_marked);
        hits.push((chip_area, Does::Priority(priority)));
        x += chip_area.width + 1;
    }
}

/// Says in `area` which tasks the one of the dialog waits for: one with its title, and more
/// with their numbers.
pub(crate) fn earlier(app: &App, form: &Form, canvas: &mut Canvas<'_>, look: Look, area: Rect) {
    let theme = look.theme;
    let chosen: Vec<TaskId> = form.schedule.after.iter().copied().collect();
    let live = &app.spaces.shown().live;
    let (said, hue) = match chosen[..] {
        [] => ("no other task".to_owned(), Hue::Dim),
        [only] => {
            let title = live.task(only).map_or("", title);
            (format!("task {only}  {title}"), Hue::Text)
        }
        _ => {
            let ids: Vec<String> = chosen.iter().map(ToString::to_string).collect();
            (format!("tasks {}", ids.join(", ")), Hue::Text)
        }
    };
    canvas.fill(area, theme.ground(Hue::Surface));
    let room = usize::from(area.width.saturating_sub(2));
    canvas.put(area.x + 1, area.y, &fit(&said, room), theme.fg(hue));
}

/// Draws the list in the middle of `screen`. Returns where the cursor belongs.
pub(crate) fn draw(
    app: &App,
    form: &mut Form,
    ui: &mut Ui<'_>,
    screen: Rect,
) -> Option<(u16, u16)> {
    let look = app.look_on_top();
    let theme = look.theme;
    let width = WIDTH.min(screen.width.saturating_sub(4));
    let height = HEIGHT.min(screen.height);
    if width < 12 || height <= OTHER_ROWS {
        return None;
    }
    let frame = centered(screen, width, height);
    let mut ui = ui.within(frame);
    let title = match form.purpose {
        Purpose::Act(_, task) => format!("Task {task} starts after"),
        _ => "The new task starts after".to_owned(),
    };
    ui.form(screen, frame, (&title, Hue::Blue), None);
    let Ui { canvas, hits, .. } = &mut ui;
    let row = |y: u16| Rect {
        x: frame.x + 2,
        y: frame.y + y,
        width: width - 4,
        height: 1,
    };
    canvas.put(frame.x + 2, frame.y + 1, "find", theme.fg(Hue::Dim));
    let find = Rect {
        x: frame.x + 7,
        width: width - 9,
        ..row(1)
    };
    let tasks = app.tasks_to_wait_for(form);
    let at = App::place_in_list(form, &tasks);
    let (error, room) = error_below_list(form.error.as_deref(), width - 4, height - OTHER_ROWS);
    let visible = usize::from(room);
    let list = form.schedule.list.as_mut()?;
    let hint = "a word of the title, a state, or a number";
    let cursor = field(canvas, theme, find, &mut list.find, hint);
    list.first = scrolled(list.first, Some(at..=at), visible, tasks.len());
    let first = list.first;
    if tasks.is_empty() {
        let says = if list.find.text().trim().is_empty() {
            "There is no other open task."
        } else {
            "No open task matches."
        };
        canvas.put(frame.x + 2, frame.y + 3, says, theme.fg(Hue::Dim));
    }
    for ((index, task), y) in tasks.iter().enumerate().skip(first).take(visible).zip(3..) {
        let is_chosen = form.schedule.after.contains(&task.id);
        draw_task(task, is_chosen, index == at, canvas, look, row(y));
        hits.push((row(y), Does::After(task.id)));
    }
    let below = tasks.len().saturating_sub(first + visible);
    if first + below > 0 {
        edge_hint(canvas, frame, &format!("↑ {first}  ↓ {below} more"), theme);
    }
    let errors_at = height - 2 - u16::try_from(error.len()).unwrap_or(0);
    for (line, y) in error.iter().zip(errors_at..) {
        canvas.put(frame.x + 2, frame.y + y, line, theme.bold(Hue::Red));
    }
    let bottom = row(height - 2);
    let all = [
        Button::new(KeyCode::Enter, "enter", "done").filled(Hue::Blue),
        Button::new(KeyCode::Char(' '), "space", "choose"),
        Button::new(KeyCode::Esc, "esc", "back"),
    ];
    let used = buttons(canvas, look, bottom, &all, hits);
    let room = usize::from(bottom.width.saturating_sub(used + 1));
    let count = form.schedule.after.len();
    let hint = fit(&format!("↑ ↓  move   {count} chosen"), room);
    canvas.put(bottom.x + used + 1, bottom.y, &hint, theme.fg(Hue::Dim));
    cursor
}

/// Draws `task` in its `row` of the list: whether it is chosen, its number, its title, and
/// its state.
fn draw_task(
    task: &Task,
    is_chosen: bool,
    is_marked: bool,
    canvas: &mut Canvas<'_>,
    look: Look,
    row: Rect,
) {
    let theme = look.theme;
    row_ground(canvas, look, row, is_marked);
    let style = |hue| {
        if is_marked {
            theme.bold(hue)
        } else {
            theme.fg(hue)
        }
    };
    let mark = if is_chosen { "[x]" } else { "[ ]" };
    canvas.put(row.x, row.y, mark, style(Hue::Text));
    let number = format!("{:>4}", task.id.get());
    canvas.put(row.x + 4, row.y, &number, style(Hue::Yellow));
    let title_at = row.x + 5 + columns(&number);
    let state_at = row.right().saturating_sub(STATE_WIDTH);
    let room = usize::from(state_at.saturating_sub(title_at + 1));
    canvas.put(title_at, row.y, &fit(title(task), room), style(Hue::Text));
    if state_at > title_at {
        let state = state_said(task.state);
        canvas.put(state_at, row.y, &state, theme.fg(Hue::Dim));
    }
}
