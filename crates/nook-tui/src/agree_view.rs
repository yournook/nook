//! Drawing how far the issues of GitHub are read, and the dialog with those that wait for a
//! person.

use nook_client::text::one_line;

use crate::agree::{AgreeDialog, Opened, State, Waiting, waiting};
use crate::app::{App, Bottom};
use crate::card::age;
use crate::dialog::pager_rows;
use crate::form_view::{WIDTH, centered};
use crate::parts::{Button, columns, scrolled};
use crate::text::sentence;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};
use crate::ui_settings::KeyAction;

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

/// The rows on the screen that the dialog leaves free: the first one, the one for a
/// message, and the last one.
const FREE_ROWS: u16 = 3;

/// The rows of the dialog that are not for the list or the text: the border, two about what
/// is shown, the keys, and an empty row above each of these two.
const OTHER_ROWS: u16 = 7;

/// Whether there is something to say about the issues: some wait for a person, or something is
/// wrong with reading them.
pub(crate) fn has_news(app: &App) -> bool {
    let issues = app.space_with_issues().live.issues();
    issues.is_some_and(|sync| {
        !waiting(sync).is_empty() || sync.problem.is_some() || sync.no_tasks.is_some()
    })
}

/// Says in the second `row` of the board how many issues wait for a person, and why the issues
/// could not be read or none gets a task.
pub(crate) fn line(app: &App, ui: &mut Ui<'_>, row: Rect) {
    let space = app.space_with_issues();
    let Some(sync) = space.live.issues() else {
        return;
    };
    let theme = ui.theme();
    let place = { app.names(space) }.map_or_default(|name| format!(" in {}", one_line(&name)));
    let count = match waiting(sync).len() {
        0 => String::new(),
        1 => format!("? 1 issue waits for you{place}"),
        count => format!("? {count} issues wait for you{place}"),
    };
    let ago = { sync.last_read }.map(|read| format!("read {} ago", age(read, app.clock)));
    // The list of those that get no task is as old as the last reading, so a newer problem goes
    // before it.
    let problem = match (&sync.problem, &sync.no_tasks) {
        (Some(problem), _) => {
            let ago = ago.map_or_else(|| "not read".to_owned(), |ago| format!("last {ago}"));
            format!("! Issues{place} {ago}: {}", one_line(problem))
        }
        (None, Some(why)) => format!("! No issue{place} gets a task: {}", one_line(why)),
        (None, None) => String::new(),
    };
    ui.fill(row, Hue::Ground);
    let mut row = row.inset();

    let keys = app.settings.keys();
    let button = if count.is_empty() {
        Button::of(keys, KeyAction::ReadIssues, "Read now")
    } else {
        Button::of(keys, KeyAction::WaitingIssues, "Look")
    };
    // The keys do something else there.
    let is_behind = app.details.is_some()
        || app.closed.is_some()
        || app.list_has_keys()
        || matches!(app.bottom, Bottom::Find(_) | Bottom::Command(_));
    if !is_behind && columns(&count) + 1 + button.width() <= row.width {
        let at = row.take_right(button.width());
        ui.buttons(at, &[button]);
        row.take_right(1);
    }
    if !count.is_empty() {
        ui.put_next(&mut row, &count, theme.bold(Hue::Yellow));
        row.take_left(2);
    }
    ui.put(row, &problem, theme.fg(Hue::Red));
}

/// Draws the dialog in the middle of `screen`, if it is open.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) {
    let Some(mut dialog) = app.agree.take() else {
        return;
    };
    if let Some(open) = &mut dialog.open {
        let title = app.titled(&format!("Issue #{}", open.issue), None);
        draw_text(open, &title, ui, screen);
    } else {
        let title = app.titled("Waits for you on GitHub", None);
        draw_list(&app.waiting_issues(), &mut dialog, &title, ui, screen);
    }
    app.agree = Some(dialog);
}

/// How many rows of a dialog on `screen` can be for its list or its text.
fn most_rows(screen: Rect) -> u16 {
    screen.height.saturating_sub(FREE_ROWS + OTHER_ROWS)
}

/// Where a dialog with `rows` for its list or its text is.
fn frame_of(screen: Rect, rows: u16) -> Rect {
    let width = WIDTH.min(screen.width.saturating_sub(4));
    centered(screen, width, (rows + OTHER_ROWS).min(screen.height))
}

fn draw_list(
    all: &[Waiting],
    dialog: &mut AgreeDialog,
    title: &str,
    ui: &mut Ui<'_>,
    screen: Rect,
) {
    let rows = u16::try_from(all.len().max(1)).unwrap_or(u16::MAX);
    let rows = rows.min(most_rows(screen));
    let frame = frame_of(screen, rows);
    let mut ui = ui.within(frame);
    let mut rest = ui.dialog(screen, frame, (title, Hue::Blue));
    let theme = ui.theme();
    let dim = theme.fg(Hue::Dim);
    let mut list = rest.take_top(rows);
    let room = usize::from(rows);
    dialog.at = dialog.at.min(all.len().saturating_sub(1));
    dialog.first = scrolled(dialog.first, Some(dialog.at..=dialog.at), room, all.len());
    if all.is_empty() {
        ui.put(list.inset(), "No issue waits for you.", dim);
    }
    for (at, waiting) in { all.iter().enumerate() }.skip(dialog.first).take(room) {
        let mut row = list.take_top(1);
        let is_chosen = at == dialog.at;
        ui.row_ground(row, is_chosen);
        ui.hits.push((row, Does::Pick(at)));
        let mark = if is_chosen { "▌" } else { " " };
        ui.put_next(&mut row, mark, theme.fg(Hue::Yellow));
        let (name, text) = match waiting {
            Waiting::Issue(issue) => (format!("#{}", issue.number), &issue.title),
            Waiting::Circle(circle) => ("? In a circle:".to_owned(), circle),
        };
        ui.put_next(&mut row, &name, theme.bold(Hue::Yellow));
        row.take_left(1);
        let style = theme.marked(Hue::Text, is_chosen);
        ui.put(row, &one_line(text), style);
    }
    if all.len() > room {
        let hint = format!("{} of {}", dialog.at + 1, all.len());
        ui.hint(frame, &hint);
    }

    let chosen = all.get(dialog.at);
    let about = match chosen {
        Some(Waiting::Issue(issue)) => {
            // After it is the command that agrees, which has a key here.
            let why = issue.reason.split(';').next().unwrap_or_default();
            // A login stays as it is written.
            if why.contains(", who wrote it") {
                one_line(why)
            } else {
                sentence(&one_line(why))
            }
        }
        Some(Waiting::Circle(_)) => {
            "Each would wait for itself. Remove one of these blockers on GitHub.".to_owned()
        }
        None => String::new(),
    };
    let mut note = rest;
    note.take_top(1);
    ui.put_lines(note.take_top(2).inset(), &about, dim);
    let mut keys = Vec::new();
    if matches!(chosen, Some(Waiting::Issue(_))) {
        keys.push(Button::new(KeyCode::Enter, "enter", "Read it").filled(Hue::Blue));
    }
    keys.extend([
        Button::new(KeyCode::Char('S'), "S", "Read GitHub now"),
        Button::new(KeyCode::Esc, "esc", "Close"),
    ]);
    ui.foot(rest.row(4), &keys, "j k Choose");
}

fn draw_text(open: &mut Opened, title: &str, ui: &mut Ui<'_>, screen: Rect) {
    let room = WIDTH.min(screen.width.saturating_sub(4)).saturating_sub(4);
    let most = most_rows(screen);
    let rows = open.pager.view(room.into(), most.into(), None).len();
    let rows = u16::try_from(rows).unwrap_or(most);
    let frame = frame_of(screen, rows);
    let mut ui = ui.within(frame);
    let hue = match &open.state {
        State::Read(shown) if shown.needs_agreement() => Hue::Green,
        _ => Hue::Blue,
    };
    let mut rest = ui.dialog(screen, frame, (title, hue));
    let text = rest.take_top(rows);
    let hint = pager_rows(&mut ui, text, &mut open.pager, (None, None));
    ui.hint(frame, &hint);

    let mut note = rest;
    note.take_top(1);
    let note = note.take_top(2).inset();
    let mut keys = Vec::new();
    let mut leaves = "Back";
    match &mut open.state {
        State::Asked => {}
        State::Refused => {
            keys.push(Button::new(KeyCode::Enter, "enter", "Try again").filled(Hue::Blue));
        }
        State::Read(shown) => {
            let is_seen = !text.inset().is_empty() && open.pager.shows_its_end();
            shown.is_read |= is_seen;
            if let Some(error) = &shown.error {
                ui.put_lines(note, error, ui.theme().bold(Hue::Red));
            } else {
                let url = shown.plan.issue.url.as_str();
                let mut link = note.row(0);
                ui.page_link(link.take_left(columns(url)), &[url]);
            }
            if shown.needs_agreement() {
                leaves = "Leave it out";
                let agree = Button::new(KeyCode::Char('a'), "a", "Agree");
                keys.push(if shown.is_read && !shown.is_sending {
                    agree.filled(Hue::Green)
                } else {
                    agree.dimmed()
                });
            }
            keys.push(Button::new(KeyCode::Char('O'), "O", "On GitHub"));
        }
    }
    keys.push(Button::new(KeyCode::Esc, "esc", leaves));
    let moves = if hint.is_empty() {
        ""
    } else {
        "j k Scroll  g G First, last"
    };
    ui.foot(rest.row(4), &keys, moves);
}
