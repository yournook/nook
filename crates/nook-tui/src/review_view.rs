//! Drawing what the tasks of the marked issues would be, before they are created.

use nook_core::dependency::Blocker;
use nook_core::queue::Priority;
use nook_core::scheduler::Needed;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

use crate::app::App;
use crate::form::Form;
use crate::form_view::{VALUE_AT, WIDTH, agents, centered};
use crate::issues_view::tabs;
use crate::number::Numbered;
use crate::parts::{Button, scrolled};
use crate::review::{Entry, can_be_added, ignored};
use crate::text::wrap_words;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};

/// How tall the dialog is.
const HEIGHT: u16 = 21;

/// How many rows an error or a notice has at most.
const SAID_ROWS: usize = 4;

/// How many rows a task has.
const ENTRY_ROWS: u16 = 2;

/// Where the second row of a task begins, below the number of its issue.
const BELOW_NUMBER: u16 = 4;

/// Draws the dialog in the middle of `screen`.
pub(crate) fn draw(app: &App, form: &mut Form, ui: &mut Ui<'_>, screen: Rect) {
    let width = WIDTH.min(screen.width.saturating_sub(4));
    let height = HEIGHT.min(screen.height);
    if width < 12 || height < 4 {
        return;
    }
    let frame = centered(screen, width, height);
    let entries = app.entries(form);
    let (at, count) = (form.review.place(&entries), entries.len());
    let mut ui = ui.within(frame);
    let look = ui.look;
    let dim = ui.theme().fg(Hue::Dim);
    let mut area = ui
        .form(screen, frame, ("New tasks", Hue::Blue), None)
        .inset();

    let bottom = area.take_bottom(1);
    if form.sending {
        ui.put(bottom, "Asking the daemon…", ui.theme().bold(Hue::Blue));
    } else if form.review.is_reading {
        ui.put(bottom, "Asking GitHub…", ui.theme().bold(Hue::Blue));
    } else {
        ui.buttons(bottom, &all_buttons(form, &entries));
    }
    let error = form.error.as_deref().unwrap_or_default();
    put_from_below(&mut ui, &mut area, error, Hue::Red);
    let mut agent = area.take_bottom(1);
    let label = agent.take_left(VALUE_AT);
    ui.put(label, "agent", ui.theme().bold(Hue::Yellow));
    if agent.height > 0 {
        agents(app, form, &mut ui.canvas, look, agent, ui.hits);
    }
    tabs(&mut ui.canvas, look, area.take_top(1), true, ui.hits);
    area.take_top(1);
    if let Some(failure) = &form.review.failure {
        let lines = wrap_words(failure, area.width.into(), area.height.into());
        for (line, row) in lines.iter().zip(area.rows()) {
            ui.put(row, line, ui.theme().bold(Hue::Red));
        }
        return;
    }
    let notice = notice(app, form, &entries);
    put_from_below(&mut ui, &mut area, &notice, Hue::Yellow);

    let visible = usize::from(area.height / ENTRY_ROWS);
    let first = scrolled(form.review.first, Some(at..=at), visible, count);
    for (place, entry) in entries.iter().enumerate().skip(first).take(visible) {
        let row = area.take_top(ENTRY_ROWS);
        ui.row_ground(row, place == at);
        ui.hits.push((row, Does::Planned(entry.number())));
        draw_entry(&mut ui, row, (place + 1, place == at), entry);
    }
    let below = count.saturating_sub(first + visible);
    let more = if first + below > 0 {
        format!("↑ {first}  ↓ {below} more   ")
    } else {
        String::new()
    };
    ui.hint(frame, &format!("{more}↑ ↓  choose   ← →  another agent"));
    if count == 0 && !form.review.is_reading {
        ui.put(area.row(0), "Nothing to create.", dim);
    }
    form.review.first = first;
}

/// Writes `text` in the last rows of `area`, wrapped, with an empty row above it, and takes
/// them away. Without a text, only the empty row is taken.
fn put_from_below(ui: &mut Ui<'_>, area: &mut Rect, text: &str, hue: Hue) {
    let lines = wrap_words(text, area.width.into(), SAID_ROWS);
    for line in lines.iter().rev() {
        let row = area.take_bottom(1);
        ui.put(row, line, ui.theme().bold(hue));
    }
    area.take_bottom(1);
}

fn all_buttons(form: &Form, entries: &[Entry<'_>]) -> Vec<Button> {
    let letter = |key: char, label, name| Button::new(KeyCode::Char(key), label, name);
    let cancel = Button::new(KeyCode::Esc, "esc", "cancel");
    if form.lacks_something() {
        let again = Button::new(KeyCode::Enter, "enter", "try again");
        return vec![again.filled(Hue::Blue), cancel];
    }
    if entries.is_empty() {
        return vec![cancel];
    }
    let create = format!("create {}", entries.len());
    let mut all = vec![Button::new(KeyCode::Enter, "enter", create).filled(Hue::Blue)];
    if ignored(entries).into_iter().any(can_be_added) {
        all.push(letter('a', "a", "add"));
    }
    all.extend([
        letter('p', "p", "priority"),
        letter('o', "o", "read"),
        letter('x', "x", "remove"),
        cancel,
    ]);
    all
}

/// What the user has to know about the tasks as a whole.
fn notice(app: &App, form: &Form, entries: &[Entry<'_>]) -> String {
    let left_out = app.left_out(form).into_iter();
    let left_out = left_out
        .map(|(issue, task)| format!("#{issue} has task {task} already, so it is left out."));
    let (open, others): (Vec<&Blocker>, Vec<&Blocker>) = ignored(entries)
        .into_iter()
        .partition(|it| can_be_added(it));
    let open = (!open.is_empty()).then(|| {
        format!(
            "Not marked, but blocks a task: {}. No task waits for it unless you press a to add it.",
            joined(&open)
        )
    });
    let others = (!others.is_empty()).then(|| format!("No task waits for {}.", joined(&others)));
    let all: Vec<String> = left_out.chain(open).chain(others).collect();
    all.join(" ")
}

fn joined<T: ToString>(all: &[T]) -> String {
    let all: Vec<String> = all.iter().map(T::to_string).collect();
    all.join(", ")
}

/// Draws the task that starts as number `place` in the two rows of `area`.
fn draw_entry(ui: &mut Ui<'_>, area: Rect, (place, is_chosen): (usize, bool), entry: &Entry<'_>) {
    let theme = ui.theme();
    let style = |hue| {
        if is_chosen {
            theme.bold(hue)
        } else {
            theme.fg(hue)
        }
    };
    let issue = &entry.from.issue;
    let mut row = area.row(0);
    let before = row.take_left(BELOW_NUMBER);
    ui.put(before, &format!("{place:>2}"), theme.fg(Hue::Dim));
    let hue = match entry.priority {
        Priority::Low => Hue::Dim,
        Priority::Normal => Hue::Text,
        Priority::Urgent => Hue::Yellow,
    };
    ui.put_last(&mut row, &format!("  {}", entry.priority), theme.fg(hue));
    let number = format!("#{}", issue.number);
    let listed = Numbered::Listed(issue.clone());
    ui.put_linked(&mut row, &number, style(Hue::Yellow), Some(&listed));
    row.take_left(1);
    ui.put(row, &issue.title, style(Hue::Text));

    let mut row = area.row(1);
    row.take_left(BELOW_NUMBER);
    let author = &entry.from.author;
    if entry.from.is_by_member {
        ui.put_next(&mut row, &format!("by {author}"), theme.fg(Hue::Dim));
    } else {
        let author = format!("by {author}, not a member");
        ui.put_next(&mut row, &author, theme.bold(Hue::Yellow));
    }
    if !entry.after.is_empty() {
        let after: Vec<String> = entry.after.iter().map(said).collect();
        let after = format!("  waits for {}", after.join(", "));
        ui.put_next(&mut row, &after, theme.fg(Hue::Cyan));
    }
    if !entry.ignores.is_empty() {
        let ignores = format!("  not for {}", joined(&entry.ignores));
        ui.put_next(&mut row, &ignores, theme.fg(Hue::Yellow));
    }
}

/// How a task that another one waits for is called.
fn said(needed: &Needed) -> String {
    match needed {
        Needed::Task(task) => format!("task {task}"),
        Needed::Name(name) => name.clone(),
    }
}
