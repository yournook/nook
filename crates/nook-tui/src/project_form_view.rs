//! Drawing the dialogs about a project.

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::App;
use crate::canvas::Canvas;
use crate::form_view::{VALUE_AT, WIDTH, centered, field};
use crate::parts::{Button, Look, buttons, edge_hint, error_below_list, row_ground};
use crate::project_form::{Change, PATH_HINT, ProjectForm};
use crate::text::{fit, fit_end, wrap_words};
use crate::theme::{Hue, Theme};
use crate::ui::{Does, Ui};

/// How tall the dialog that adds a project is.
const ADD_HEIGHT: u16 = 17;

/// How many of its rows are not for repositories: the borders, the note, the
/// field and the empty rows around it, the error, and the buttons.
const OTHER_ROWS: u16 = 8;

/// How wide the names of the repositories are at most, in the list of them.
const NAME_WIDTH: u16 = 24;

/// How many columns of a title are for the name of the project.
const TITLE_NAME: usize = 24;

/// How many rows an error has at least.
const ERROR_ROWS: usize = 4;

/// What the dialog that adds a project says above its field.
const NOTE: &str = "A Git repository on this computer. Find it, or write its path.";

/// Draws the open dialog about a project in the middle of `screen`. Returns where
/// the cursor belongs, if it has a field.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<(u16, u16)> {
    let mut form = app.project_form.take()?;
    let cursor = match form.change {
        Change::Add => draw_add(app, &mut form, ui, screen),
        Change::Rename(_) | Change::Remove(_) | Change::Stop(_) | Change::Start(_) => {
            draw_about(app, &mut form, ui, screen)
        }
    };
    app.project_form = Some(form);
    cursor
}

/// The dialog that finds a repository to add.
fn draw_add(
    app: &mut App,
    form: &mut ProjectForm,
    ui: &mut Ui<'_>,
    screen: Rect,
) -> Option<(u16, u16)> {
    let look = app.look_on_top();
    let theme = look.theme;
    let width = WIDTH.min(screen.width.saturating_sub(4));
    let height = ADD_HEIGHT.min(screen.height);
    if width < 12 || height < 4 {
        return None;
    }
    let frame = centered(screen, width, height);
    let mut ui = ui.within(frame);
    ui.form(screen, frame, ("Add a project", Hue::Blue), None);
    let Ui { canvas, hits, .. } = &mut ui;
    let row = |y: u16| Rect {
        x: frame.x + 2,
        y: frame.y + y,
        width: width - 4,
        height: 1,
    };
    let room = usize::from(width - 4);
    let last = row(height - 2);
    let error = form.error.as_deref();
    let (error, listed) = error_below_list(error, width - 4, height.saturating_sub(OTHER_ROWS));
    let errors_at = frame.y + height - 2 - u16::try_from(error.len()).unwrap_or(0);
    let mut cursor = None;
    {
        let mut canvas = canvas.within(Rect {
            height: height - 2,
            ..frame
        });
        canvas.put(row(1).x, row(1).y, &fit(NOTE, room), theme.fg(Hue::Text));
        canvas.put(row(3).x, row(3).y, "find", theme.fg(Hue::Text));
        let find = Rect {
            x: frame.x + 7,
            width: width - 9,
            ..row(3)
        };
        if height > 5 {
            cursor = field(&mut canvas, theme, find, &mut form.field, "");
        }
        let area = Rect {
            height: listed,
            ..row(5)
        };
        repositories(form, &mut canvas, look, area, hits);
        let style = theme.bold(Hue::Red);
        for (line, y) in error.iter().zip(errors_at..) {
            canvas.put(frame.x + 2, y, line, style);
        }
    }
    let rows = form.rows().len();
    let visible = usize::from(listed);
    let (first, below) = (
        form.first_row,
        rows.saturating_sub(form.first_row + visible),
    );
    if first + below > 0 {
        edge_hint(canvas, frame, &format!("↑ {first}  ↓ {below} more"), theme);
    }
    let adds = (rows > 0).then(|| Button::new(KeyCode::Enter, "enter", "add").filled(Hue::Blue));
    let hint = Some("↑ ↓  choose");
    last_row(form, (canvas, look, hits), last, (adds, hint, Hue::Blue));
    if form.sending {
        cursor = None;
    }
    cursor
}

/// The repositories that match, or why there are none, in `area`.
fn repositories(
    form: &mut ProjectForm,
    canvas: &mut Canvas<'_>,
    look: Look,
    area: Rect,
    hits: &mut Vec<(Rect, Does)>,
) {
    let theme = look.theme;
    let dim = theme.fg(Hue::Dim);
    let room = usize::from(area.width);
    if area.height == 0 {
        return;
    }
    let mut canvas = canvas.within(Rect {
        x: area.x.saturating_sub(1),
        width: area.width + 2,
        ..area
    });
    let rows = form.rows();
    let visible = usize::from(area.height);
    let at = form.at(rows.len());
    let first = form
        .first_row
        .min(rows.len().saturating_sub(visible))
        .clamp((at + 1).saturating_sub(visible), at);
    form.first_row = first;
    let name_width = (area.width / 3).clamp(6, NAME_WIDTH);
    let path_at = area.x + name_width + 1;
    let path_room = usize::from(area.width.saturating_sub(name_width + 1));
    let shown = rows.iter().enumerate().skip(first).take(visible);
    for ((index, &row), y) in shown.zip(area.y..area.bottom()) {
        let chosen = index == at;
        let line = Rect {
            x: area.x - 1,
            y,
            width: area.width + 2,
            height: 1,
        };
        row_ground(&mut canvas, look, line, chosen);
        hits.push((line, Does::Pick(index)));
        let (name, path) = form.texts(row);
        let style = if chosen {
            theme.bold(Hue::Text)
        } else {
            theme.fg(Hue::Text)
        };
        canvas.put(area.x, y, &fit(name, usize::from(name_width - 1)), style);
        canvas.put(path_at, y, &fit_end(path, path_room), theme.fg(Hue::Text));
    }
    // What is said goes below the rows.
    let drawn = rows.len().saturating_sub(first).min(visible);
    let mut next = area.y + u16::try_from(drawn).unwrap_or(0);
    let mut say = |text: &str, style: Style| {
        if next < area.bottom() {
            canvas.put(area.x, next, &fit(text, room), style);
            next += 1;
        }
    };
    match &form.found {
        None => say("Looking for repositories…", dim),
        Some(Err(error)) => {
            say(error, theme.bold(Hue::Red));
            if rows.is_empty() {
                say(PATH_HINT, dim);
            }
        }
        Some(Ok(_)) if rows.is_empty() => say(&format!("Nothing found. {PATH_HINT}"), dim),
        Some(Ok(_)) => {}
    }
}

/// What a dialog about the shown project says.
struct About {
    title: String,
    hue: Hue,
    /// What its main button says.
    verb: &'static str,
    lines: Vec<(Line, Style)>,
}

/// What the dialog about one project says.
fn about(form: &ProjectForm, theme: Theme, room: usize) -> About {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let name = fit(&form.label, TITLE_NAME);
    let wrapped = |said: &str, style: Style| {
        let rows = wrap_words(said, room, 3).into_iter();
        rows.map(move |row| (Line::Text(row), style))
    };
    if matches!(form.change, Change::Stop(_)) {
        let stays = "No agent and no gate starts in it until you start it again. A step \
                     that runs goes on to its end, and the queue stays as it is.";
        let mut lines: Vec<_> = wrapped(stays, text).collect();
        lines.extend([
            (Line::Text(String::new()), text),
            (Line::Field("why", "you can leave this empty"), text),
        ]);
        About {
            title: format!("Stop {name}"),
            hue: Hue::Yellow,
            verb: "stop",
            lines,
        }
    } else if matches!(form.change, Change::Start(_)) {
        let mut lines: Vec<_> = wrapped(&form.stop, theme.bold(Hue::Text)).collect();
        lines.push((Line::Text(String::new()), text));
        lines.extend(wrapped("Its tasks go on in the order of the queue.", text));
        About {
            title: format!("Start {name}"),
            hue: Hue::Green,
            verb: "start",
            lines,
        }
    } else if matches!(form.change, Change::Remove(_)) {
        let path = fit_end(&form.folder, room);
        let mut lines = vec![
            (Line::Text(path), theme.bold(Hue::Text)),
            (
                Line::Text("Nook no longer shows it and runs no tasks in it.".to_owned()),
                text,
            ),
            (Line::Text(String::new()), text),
        ];
        let kept = "Nothing is deleted: the repository, its branches, its worktrees, \
                    nook.toml, and the tasks stay as they are.";
        lines.extend(wrapped(kept, text));
        let again = "Add it again with n, and its tasks are back.";
        lines.push((Line::Text(again.to_owned()), dim));
        About {
            title: format!("Remove {name} from nook"),
            hue: Hue::Red,
            verb: "remove",
            lines,
        }
    } else {
        About {
            title: format!("Project {name}"),
            hue: Hue::Blue,
            verb: "save",
            lines: vec![
                (Line::Field("name", ""), text),
                (Line::Text(String::new()), text),
                (Line::Folder, dim),
            ],
        }
    }
}

/// The dialogs about the project that is shown.
fn draw_about(
    app: &mut App,
    form: &mut ProjectForm,
    ui: &mut Ui<'_>,
    screen: Rect,
) -> Option<(u16, u16)> {
    let look = app.look_on_top();
    let theme = look.theme;
    let width = WIDTH.min(screen.width.saturating_sub(4));
    let room = usize::from(width.saturating_sub(4));
    if room < 8 {
        return None;
    }
    let About {
        title,
        hue,
        verb,
        lines,
    } = about(form, theme, room);
    let len = |lines: usize| u16::try_from(lines).unwrap_or(u16::MAX);
    // The error has the rows that the text does not need.
    let rows = usize::from(screen.height.saturating_sub(len(lines.len()) + 3));
    let error = match &form.error {
        Some(error) => wrap_words(error, room, rows.max(ERROR_ROWS)),
        None => vec![String::new()],
    };
    // The borders, the error, and the buttons.
    let fixed = len(error.len()) + 3;
    let most = usize::from(screen.height.saturating_sub(fixed));
    let lines: Vec<_> = lines.into_iter().take(most).collect();
    let height = (len(lines.len()) + fixed).min(screen.height);
    if height < 3 {
        return None;
    }
    let frame = centered(screen, width, height);
    let mut ui = ui.within(frame);
    ui.form(screen, frame, (&title, hue), None);
    let Ui { canvas, hits, .. } = &mut ui;
    let buttons_at = frame.bottom().saturating_sub(2);
    let errors_at = buttons_at.saturating_sub(len(error.len()));
    let mut cursor = None;
    {
        let mut canvas = canvas.within(Rect {
            height: errors_at.saturating_sub(frame.y),
            ..frame
        });
        for ((line, style), y) in lines.iter().zip(frame.y + 1..) {
            match line {
                Line::Text(row) => {
                    canvas.put(frame.x + 2, y, &fit(row, room), *style);
                }
                Line::Field(name, hint) => {
                    canvas.put(frame.x + 2, y, name, *style);
                    let area = Rect {
                        x: frame.x + 2 + VALUE_AT,
                        y,
                        width: width.saturating_sub(4 + VALUE_AT),
                        height: 1,
                    };
                    cursor = field(&mut canvas, theme, area, &mut form.field, hint);
                }
                Line::Folder => {
                    canvas.put(frame.x + 2, y, "folder", *style);
                    let path =
                        fit_end(&form.folder, room.saturating_sub(usize::from(VALUE_AT) + 1));
                    canvas.put(frame.x + 3 + VALUE_AT, y, &path, theme.fg(Hue::Text));
                }
            }
        }
    }
    for (row, y) in error.iter().zip(errors_at..) {
        canvas.put(frame.x + 2, y, row, theme.bold(Hue::Red));
    }
    let last = Rect {
        x: frame.x + 2,
        y: buttons_at,
        width: width.saturating_sub(4),
        height: 1,
    };
    let main = Button::new(KeyCode::Enter, "enter", verb).filled(hue);
    last_row(form, (canvas, look, hits), last, (Some(main), None, hue));
    if form.sending {
        cursor = None;
    }
    cursor
}

/// One row of what a dialog says, in the style that goes with it.
enum Line {
    Text(String),
    /// The field, with its name and what is in it while it is empty.
    Field(&'static str, &'static str),
    /// Where the repository is.
    Folder,
}

/// Draws the buttons and the keys of the dialog, or that it waits for the thread.
fn last_row(
    form: &ProjectForm,
    (canvas, look, hits): (&mut Canvas<'_>, Look, &mut Vec<(Rect, Does)>),
    last: Rect,
    (main, hint, hue): (Option<Button>, Option<&str>, Hue),
) {
    let theme = look.theme;
    if form.sending {
        let waits = match form.change {
            Change::Add => "Adding the project…",
            Change::Rename(_) => "Saving the name…",
            Change::Remove(_) | Change::Stop(_) | Change::Start(_) => "Asking the daemon…",
        };
        canvas.put(last.x, last.y, waits, theme.bold(hue));
        return;
    }
    let all: Vec<Button> = main
        .into_iter()
        .chain([Button::new(KeyCode::Esc, "esc", "cancel")])
        .collect();
    let used = buttons(canvas, look, last, &all, hits);
    if let Some(hint) = hint {
        let room = usize::from(last.width.saturating_sub(used + 1));
        canvas.put(
            last.x + used + 1,
            last.y,
            &fit(hint, room),
            theme.fg(Hue::Dim),
        );
    }
}
