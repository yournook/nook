use nook_protocol::task::{Task, TaskId};
use nook_words::say;

use crate::app::App;
use crate::form::{Form, Purpose};
use crate::form_view::{chips, find_row, finder, foot};
use crate::parts::{Button, columns, out_of_view, scrolled};
use crate::schedule::PRIORITIES;
use crate::text::sentence;
use crate::theme::{Hue, Theme};
use crate::ui::{Area as _, Does, Ui};

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Style;

const HEIGHT: u16 = 19;
const OTHER_ROWS: u16 = 7;

/// If no state needs more, so that the titles do not jump when a task moves.
const STATE_WIDTH: u16 = 12;

pub(crate) fn says(app: &App, form: &Form, theme: Theme) -> Vec<(String, Style)> {
    let given_up = app.given_up(form).into_iter().map(|(earlier, state)| {
        let why = say!(
            "Task {earlier} was {state}, so this one never starts.",
            earlier,
            state = state.words()
        );
        (why, theme.bold(Hue::Yellow))
    });
    let rules = [
        say!("It starts once the tasks below are done."),
        say!("The highest priority starts first."),
        "",
    ];
    let rules = rules.map(|line| (line.to_owned(), theme.fg(Hue::Text)));
    given_up.chain(rules).collect()
}

pub(crate) fn priorities(form: &Form, ui: &mut Ui<'_>, area: Rect) {
    let names = PRIORITIES.map(|priority| priority.to_string());
    let mut all = PRIORITIES.iter();
    let marked = all.position(|&priority| priority == form.schedule.priority);
    let does = |at: usize| Does::Priority(PRIORITIES[at]);
    chips(ui, area, &names, marked, does);
}

pub(crate) fn earlier(app: &App, form: &Form, ui: &mut Ui<'_>, area: Rect) {
    let chosen: Vec<TaskId> = form.schedule.after.iter().copied().collect();
    let live = &app.spaces.shown().live;
    let (said, hue) = match chosen[..] {
        [] => (say!("No other task").to_owned(), Hue::Dim),
        [only] => {
            let title = live.task(only).map_or_else(String::new, Task::title);
            (
                format!("{}  {title}", say!("Task {id}", id = only)),
                Hue::Text,
            )
        }
        _ => {
            let ids: Vec<String> = chosen.iter().map(ToString::to_string).collect();
            (say!("Tasks {ids}", ids = nook_words::list(ids)), Hue::Text)
        }
    };
    ui.fill(area, Hue::Surface);
    ui.put(area.inset(), &said, ui.theme().fg(hue));
}

/// Returns where the cursor belongs.
pub(crate) fn draw(
    app: &App,
    form: &mut Form,
    ui: &mut Ui<'_>,
    screen: Rect,
) -> Option<(u16, u16)> {
    if screen.height <= OTHER_ROWS {
        return None;
    }
    let title = match form.purpose {
        Purpose::Act(_, task) => say!("Task {id} starts after", id = task),
        _ => say!("The new task starts after").to_owned(),
    };
    let title = app.titled(&title, None);
    let tasks = app.tasks_to_wait_for(form);
    let at = App::place_in_list(form, &tasks);
    let error = form.error.as_deref();
    let mut finder = finder(ui, screen, &title, (HEIGHT, OTHER_ROWS), error)?;
    let ui = &mut finder.ui;
    let dim = ui.theme().fg(Hue::Dim);
    let list = form.schedule.list.as_mut()?;
    let hint = say!("A word of the title, a state, or a number");
    let cursor = find_row(ui, finder.rest.row(0), Hue::Dim, &mut list.find, hint);
    let visible = usize::from(finder.listed);
    list.first = scrolled(list.first, Some(at..=at), visible, tasks.len());
    let first = list.first;
    finder.rest.take_top(2);
    let mut rows = finder.rest.take_top(finder.listed);
    if tasks.is_empty() {
        let says = if list.find.text().trim().is_empty() {
            say!("There is no other open task.")
        } else {
            say!("No open task matches.")
        };
        ui.put(rows, says, dim);
    }
    let states = tasks.iter().map(|task| columns(task.state.words()));
    let state_width = states.max().unwrap_or(0).max(STATE_WIDTH);
    for (index, task) in tasks.iter().enumerate().skip(first).take(visible) {
        let is_chosen = form.schedule.after.contains(&task.id);
        let row = rows.take_top(1);
        draw_task(task, is_chosen, index == at, ui, (row, state_width));
        ui.hits.push((row, Does::After(task.id)));
    }
    ui.hint(finder.frame, &out_of_view(first, visible, tasks.len()));
    let all = [
        Button::new(KeyCode::Enter, "enter", say!("Done")).filled(Hue::Blue),
        Button::new(KeyCode::Char(' '), "space", say!("Choose")),
        Button::new(KeyCode::Esc, "esc", say!("Back")),
    ];
    let count = form.schedule.after.len();
    let hint = format!(
        "↑ ↓  {}   {}",
        say!("Move"),
        say!(one "{count} chosen", many "{count} chosen", count = count)
    );
    foot(ui, finder.last, &all, &hint);
    cursor
}

fn draw_task(
    task: &Task,
    is_chosen: bool,
    is_marked: bool,
    ui: &mut Ui<'_>,
    (mut row, state_width): (Rect, u16),
) {
    let theme = ui.theme();
    ui.row_ground(row, is_marked);
    let state = row.take_right(state_width);
    let mark = if is_chosen { "[x]" } else { "[ ]" };
    ui.put_next(&mut row, mark, theme.marked(Hue::Text, is_marked));
    row.take_left(1);
    let number = format!("{:>4}", task.id.get());
    ui.put_next(&mut row, &number, theme.marked(Hue::Yellow, is_marked));
    row.take_left(1);
    if !row.is_empty() {
        ui.put(state, &sentence(task.state.words()), theme.fg(Hue::Dim));
    }
    row.take_right(1);
    ui.put(row, &task.title(), theme.marked(Hue::Text, is_marked));
}
