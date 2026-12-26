//! Drawing the dialog about the tasks that wait for a dropped or cleaned one.

use nook_core::behind::Way;
use nook_core::task::TaskId;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

use crate::app::App;
use crate::behind::{BehindForm, Step};
use crate::form::sentence;
use crate::form_view::{WIDTH, centered, field};
use crate::parts::{Button, out_of_view, scrolled};
use crate::schedule::state_said;
use crate::text::wrap_words;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};

/// How many tasks are in view at most.
const LIST_ROWS: usize = 8;

/// How many rows a sentence and an error have at most.
const TEXT_ROWS: usize = 3;

/// Where what a way does begins in its row, after its key and its name.
const SAYS_AT: u16 = 21;

/// How wide the column at the right end of the list is.
const LAST_WIDTH: u16 = 16;

/// A task in the list: its number, its title, and how it waits or its state.
type Row = (TaskId, String, String);

/// A way in the dialog: its key, its name, and the rows that say what it does.
type Choice = (char, &'static str, Vec<String>);

/// Draws the open dialog in the middle of `screen`. Returns where the cursor belongs, if it
/// has a field.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<(u16, u16)> {
    let mut form = app.behind.take()?;
    let cursor = draw_form(app, &mut form, ui, screen);
    app.behind = Some(form);
    cursor
}

fn draw_form(
    app: &App,
    form: &mut BehindForm,
    ui: &mut Ui<'_>,
    screen: Rect,
) -> Option<(u16, u16)> {
    form.is_shown = false;
    let theme = ui.theme();
    let width = WIDTH.min(screen.width.saturating_sub(4));
    let room = width.saturating_sub(4);
    if room <= SAYS_AT {
        return None;
    }
    let (title, hue, says, main) = about(form);
    let says = wrap_words(&says, room.into(), TEXT_ROWS);
    let ways = match form.step {
        Step::Ways => ways(form, room - SAYS_AT),
        Step::Other | Step::DropAll => Vec::new(),
    };
    let rows = rows(app, form);
    let error = form.error.as_deref().unwrap_or_default();
    let error = wrap_words(error, room.into(), TEXT_ROWS);
    let len = |rows: usize| u16::try_from(rows).unwrap_or(u16::MAX);
    let field_rows = if form.has_field() { 2 } else { 0 };
    let way_rows = ways.iter().map(|(.., says)| len(says.len())).sum::<u16>();
    // The borders, the empty rows around the list, the error, and the buttons.
    let fixed = len(says.len()) + field_rows + way_rows + len(error.len().max(1)) + 5;
    let wanted = if form.has_field() {
        // The dialog keeps its height while the user types.
        LIST_ROWS
    } else {
        rows.len().min(LIST_ROWS)
    };
    let listed = len(wanted).min(screen.height.saturating_sub(fixed));
    if listed == 0 {
        return None;
    }
    let frame = centered(screen, width, fixed + listed);
    let mut ui = ui.within(frame);
    let title = app.titled_in(app.spaces.by_project(&form.project), &title, None);
    let mut rest = ui.form(screen, frame, (&title, hue), None).inset();
    for line in &says {
        ui.put(rest.take_top(1), line, theme.fg(Hue::Text));
    }
    rest.take_top(1);
    let mut cursor = None;
    if form.has_field() {
        let mut find = rest.take_top(1);
        rest.take_top(1);
        ui.put_next(&mut find, "find", theme.fg(Hue::Dim));
        find.take_left(1);
        let hint = "a word of the title, a state, or a number";
        cursor = field(&mut ui.canvas, theme, find, &mut form.find, hint);
    }
    let marked = { app.marked_behind(form) }.filter(|_| form.has_field());
    form.at = marked;
    let at = rows.iter().position(|(id, ..)| Some(*id) == marked);
    let visible = usize::from(listed);
    form.first = scrolled(form.first, at.map(|at| at..=at), visible, rows.len());
    ui.hint(frame, &out_of_view(form.first, visible, rows.len()));
    let list = rest.take_top(listed);
    if rows.is_empty() {
        let none = "No open task matches. One that is stuck is not listed.";
        ui.put(list.row(0), none, theme.fg(Hue::Dim));
    }
    for (task, row) in rows.iter().skip(form.first).zip(list.rows()) {
        draw_task(&mut ui, row, task, marked);
    }
    rest.take_top(1);
    for way in &ways {
        draw_way(&mut ui, rest.take_top(len(way.2.len())), way);
    }
    for line in &error {
        ui.put(rest.take_top(1), line, theme.bold(Hue::Red));
    }
    let bottom = rest.take_bottom(1);
    form.is_shown = true;
    if form.sending {
        ui.put(bottom, "Asking the daemon…", theme.bold(hue));
        return None;
    }
    let back = match form.step {
        Step::Ways => "leave them",
        Step::Other | Step::DropAll => "back",
    };
    let main = main.map(|verb| Button::new(KeyCode::Enter, "enter", verb).filled(hue));
    let esc = Button::new(KeyCode::Esc, "esc", back);
    let all: Vec<_> = main.into_iter().chain([esc]).collect();
    ui.buttons(bottom, &all);
    cursor
}

/// The title of the dialog with its color, what it says, and what `enter` does.
fn about(form: &BehindForm) -> (String, Hue, String, Option<&'static str>) {
    let id = form.id;
    match form.step {
        Step::Ways => (
            format!("Behind task {id}"),
            Hue::Yellow,
            format!("These wait for task {id} and never start by themselves."),
            None,
        ),
        Step::Other => (
            format!("Instead of task {id}"),
            Hue::Blue,
            format!("This {}.", form.behind.says_wait_for("the marked task")),
            Some("wait for it"),
        ),
        Step::DropAll => (
            format!("Drop what is behind task {id}"),
            Hue::Red,
            format!("This {}.", form.behind.says(id, Way::DropAll)),
            Some("drop them all"),
        ),
    }
}

/// The ways, with what each does in rows of `room` columns.
fn ways(form: &BehindForm, room: u16) -> Vec<Choice> {
    let (id, behind) = (form.id, &form.behind);
    let ways = [
        ('x', Way::DoNotWait, behind.says(id, Way::DoNotWait)),
        // Which other one is not known yet, so any will do for the name.
        ('w', Way::WaitFor(id), behind.says_wait_for("another task")),
        ('D', Way::DropAll, behind.says(id, Way::DropAll)),
    ];
    let wrapped = |says: String| wrap_words(&sentence(&says), room.into(), TEXT_ROWS);
    ways.map(|(key, way, says)| (key, way.name(), wrapped(says)))
        .into()
}

/// The tasks in the list of the dialog.
fn rows(app: &App, form: &BehindForm) -> Vec<Row> {
    if form.has_field() {
        let others = app.others_to_wait_for(form).into_iter();
        return others
            .map(|task| (task.id, task.title().clone(), state_said(task.state)))
            .collect();
    }
    let all = form.behind.all().zip(&form.titles);
    all.map(|(id, title)| {
        let waits = if form.behind.direct.contains(&id) {
            "waits for it"
        } else {
            "through another"
        };
        (id, title.clone(), waits.to_owned())
    })
    .collect()
}

fn draw_task(ui: &mut Ui<'_>, row: Rect, (id, title, last): &Row, marked: Option<TaskId>) {
    let theme = ui.theme();
    let style = |hue| {
        if marked == Some(*id) {
            theme.bold(hue)
        } else {
            theme.fg(hue)
        }
    };
    // Without a mark, there is nothing to click.
    if marked.is_some() {
        ui.row_ground(row, marked == Some(*id));
        ui.hits.push((row, Does::After(*id)));
    }
    let mut rest = row;
    ui.put_next(&mut rest, &format!("{:>4}", id.get()), style(Hue::Yellow));
    rest.take_left(1);
    let last_at = rest.take_right(LAST_WIDTH);
    rest.take_right(1);
    ui.put(rest, title, style(Hue::Text));
    ui.put(last_at, last, theme.fg(Hue::Dim));
}

fn draw_way(ui: &mut Ui<'_>, area: Rect, (key, name, says): &Choice) {
    let theme = ui.theme();
    ui.row_ground(area, false);
    ui.hits.push((area, Does::Key(KeyCode::Char(*key).into())));
    let mut rest = area;
    let mut names = rest.take_left(SAYS_AT).row(0);
    names.take_left(1);
    ui.put_next(&mut names, &key.to_string(), theme.bold(Hue::Yellow));
    names.take_left(2);
    ui.put(names, name, theme.bold(Hue::Text));
    for (line, row) in says.iter().zip(rest.rows()) {
        ui.put(row, line, theme.fg(Hue::Text));
    }
}
