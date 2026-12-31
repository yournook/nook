//! Drawing the dialogs about a project.

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::App;
use crate::form_view::{VALUE_AT, WIDTH, centered, field, find_row, finder, foot, put_error};
use crate::issues_view::around;
use crate::parts::{Button, out_of_view, scrolled};
use crate::project_form::{Change, PATH_HINT, ProjectForm};
use crate::text::{fit, fit_end, wrap_words};
use crate::theme::{Hue, Theme};
use crate::ui::{Area as _, Does, Ui};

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

/// How wide the dialog with the name and the group of a project is at most.
const PROJECT_WIDTH: u16 = 64;

/// How many rows of its list of groups are in view at most, and how many rows of the screen
/// are for the rest of it, with an error.
const GROUP_ROWS: usize = 8;
const ROWS_BESIDE_GROUPS: u16 = 15;

/// Draws the open dialog about a project in the middle of `screen`. Returns where
/// the cursor belongs, if it has a field.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<(u16, u16)> {
    let mut form = app.project_form.take()?;
    let cursor = match form.change {
        Change::Add(_) => draw_add(app, &mut form, ui, screen),
        Change::Rename(_)
        | Change::Remove(_)
        | Change::Stop(_)
        | Change::Start(_)
        | Change::RenameGroup(_)
        | Change::RemoveGroup(_) => draw_about(&mut form, ui, screen),
    };
    app.project_form = Some(form);
    cursor
}

/// The dialog that finds a repository to add.
fn draw_add(
    app: &App,
    form: &mut ProjectForm,
    ui: &mut Ui<'_>,
    screen: Rect,
) -> Option<(u16, u16)> {
    let rows = (ADD_HEIGHT, OTHER_ROWS);
    let error = form.error.as_deref();
    let mut finder = finder(ui, screen, "Add a project", rows, error)?;
    let (ui, mut rest) = (&mut finder.ui, finder.rest);
    let text = ui.theme().fg(Hue::Text);
    let note = app.machines[form.change.machine()]
        .machine
        .repository(rest.width.into());
    ui.put(rest.take_top(2).row(0), &note, text);
    let cursor = find_row(ui, rest.take_top(1), Hue::Text, &mut form.field, "");
    rest.take_top(1);
    repositories(form, ui, rest.take_top(finder.listed));
    let rows = form.rows().len();
    let hint = out_of_view(form.first_row, finder.listed.into(), rows);
    ui.hint(finder.frame, &hint);
    let adds = (rows > 0).then(|| Button::new(KeyCode::Enter, "enter", "add").filled(Hue::Blue));
    last_row(form, ui, finder.last, (adds, "↑ ↓  choose", Hue::Blue));
    cursor.filter(|_| !form.sending)
}

/// The repositories that match, or why there are none, in `area`.
fn repositories(form: &mut ProjectForm, ui: &mut Ui<'_>, mut area: Rect) {
    let theme = ui.theme();
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    if area.is_empty() {
        return;
    }
    let rows = form.rows();
    let visible = usize::from(area.height);
    let at = form.at(rows.len());
    form.first_row = scrolled(form.first_row, Some(at..=at), visible, rows.len());
    let name_width = (area.width / 3).clamp(6, NAME_WIDTH);
    let shown = rows.iter().enumerate().skip(form.first_row).take(visible);
    for (index, &row) in shown {
        let mut line = area.take_top(1);
        ui.row_ground(around(line), index == at);
        ui.hits.push((around(line), Does::Pick(index)));
        let (name, path) = form.texts(row);
        let name_at = line.take_left(name_width - 1);
        ui.put(name_at, name, theme.marked(Hue::Text, index == at));
        line.take_left(2);
        ui.put(line, &fit_end(path, line.width.into()), text);
    }
    // What is said goes below the rows.
    match &form.found {
        None => {
            ui.put(area, "Looking for repositories…", dim);
        }
        Some(Err(error)) => {
            ui.put(area.take_top(1), error, theme.bold(Hue::Red));
            if rows.is_empty() {
                ui.put(area, PATH_HINT, dim);
            }
        }
        Some(Ok(_)) if rows.is_empty() => {
            ui.put(area, &format!("Nothing found. {PATH_HINT}"), dim);
        }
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

fn wrapped(said: &str, room: usize, style: Style) -> impl Iterator<Item = (Line, Style)> + use<> {
    let rows = wrap_words(said, room, 3).into_iter();
    rows.map(move |row| (Line::Text(row), style))
}

/// What the dialog about one project or group says. It lists the groups in at most `most`
/// rows.
fn about(form: &ProjectForm, theme: Theme, room: usize, most: usize) -> About {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let name = fit(&form.label, TITLE_NAME);
    let wrapped = |said: &str, style: Style| wrapped(said, room, style);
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
        let kept = "The repository, its branches, its worktrees, nook.toml, and the tasks stay as \
                    they are. A conversation with its lead ends.";
        lines.extend(wrapped(kept, text));
        let again = "Add it again with n, and its tasks are back.";
        lines.push((Line::Text(again.to_owned()), dim));
        About {
            title: format!("Remove {name} from nook"),
            hue: Hue::Red,
            verb: "remove",
            lines,
        }
    } else if matches!(form.change, Change::RenameGroup(_)) {
        let mut lines = vec![
            (Line::Field("name", ""), text),
            (Line::Text(String::new()), text),
        ];
        lines.extend(wrapped(&form.folder, text));
        About {
            title: format!("Group {name}"),
            hue: Hue::Blue,
            verb: "save",
            lines,
        }
    } else if matches!(form.change, Change::RemoveGroup(_)) {
        let mut lines: Vec<_> = wrapped(&form.folder, theme.bold(Hue::Text)).collect();
        let stays = "Nothing is deleted: these projects, their tasks, and their worktrees \
                     stay as they are. They are in no group then.";
        lines.push((Line::Text(String::new()), text));
        lines.extend(wrapped(stays, text));
        About {
            title: format!("Remove the group {name}"),
            hue: Hue::Red,
            verb: "remove",
            lines,
        }
    } else {
        let mut lines = vec![(Line::Field("name", ""), text), (Line::Folder, dim)];
        lines.extend([(Line::Text(String::new()), text), (Line::Group, text)]);
        let group = form.group.as_ref().filter(|group| group.has_keys);
        let listed = group.map_or(0, |group| group.rows().len().min(most));
        lines.extend((0..listed).map(|at| (Line::Choice(at), text)));
        let note = "A project is in one group at most. Its board shows the tasks of its \
                    projects together.";
        lines.extend(wrapped(note, text));
        About {
            title: format!("Project {name}"),
            hue: Hue::Blue,
            verb: "save",
            lines,
        }
    }
}

/// The dialogs about the project or the group that is shown.
fn draw_about(form: &mut ProjectForm, ui: &mut Ui<'_>, screen: Rect) -> Option<(u16, u16)> {
    let theme = ui.theme();
    let widest = if form.group.is_some() {
        PROJECT_WIDTH
    } else {
        WIDTH
    };
    let width = widest.min(screen.width.saturating_sub(4));
    let room = usize::from(width.saturating_sub(4));
    if room < 8 {
        return None;
    }
    let groups = usize::from(screen.height.saturating_sub(ROWS_BESIDE_GROUPS));
    let groups = groups.clamp(1, GROUP_ROWS);
    let About {
        title,
        hue,
        verb,
        lines,
    } = about(form, theme, room, groups);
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
    let mut rest = ui.form(screen, frame, (&title, hue));
    let last = rest.take_bottom(1).inset();
    put_error(&mut ui, rest.take_bottom(len(error.len())).inset(), &error);
    let mut cursor = None;
    for (line, style) in &lines {
        let whole = rest.take_top(1);
        let row = whole.inset();
        let mut value = row;
        value.take_left(VALUE_AT);
        match line {
            Line::Text(text) => {
                ui.put(row, text, *style);
            }
            Line::Field(name, hint) => {
                ui.put(row, name, *style);
                if form.group.is_some() {
                    ui.hits.push((value, Does::GroupRow(false)));
                }
                let at = field(&mut ui, value, &mut form.field, hint);
                cursor = at.filter(|_| form.open_group().is_none());
            }
            Line::Group => {
                ui.put(row, "group", *style);
                cursor = group_row(form, &mut ui, value).or(cursor);
            }
            Line::Choice(at) => group_choice(form, &mut ui, whole, (*at, groups)),
            Line::Folder => {
                ui.put(row, "folder", *style);
                value.take_left(1);
                let path = fit_end(&form.folder, value.width.into());
                ui.put(value, &path, theme.fg(Hue::Text));
            }
        }
    }
    let main = Button::new(KeyCode::Enter, "enter", verb).filled(hue);
    let hint = match &form.group {
        Some(group) if group.has_keys => {
            let hint = out_of_view(group.first_row, groups, group.rows().len());
            ui.hint(frame, &hint);
            "↑ ↓  choose    tab  name"
        }
        Some(_) => "tab  group",
        None => "",
    };
    last_row(form, &mut ui, last, (Some(main), hint, hue));
    cursor.filter(|_| !form.sending)
}

/// The group of the project in `area`: a field that finds one while it has the keys, and else
/// what is chosen. Returns where the cursor belongs, if it is there.
fn group_row(form: &mut ProjectForm, ui: &mut Ui<'_>, area: Rect) -> Option<(u16, u16)> {
    ui.hits.push((area, Does::GroupRow(true)));
    let group = form.group.as_mut()?;
    if group.has_keys {
        return field(ui, area, &mut group.find, "find one or name a new one");
    }
    ui.fill(area, Hue::Surface);
    let label = group.label(&group.choice());
    ui.put(area.inset(), &label, ui.theme().fg(Hue::Text));
    None
}

/// The row `at` of the list of groups, of which `visible` are in view. The group that the
/// project is in now has a check.
fn group_choice(
    form: &mut ProjectForm,
    ui: &mut Ui<'_>,
    mut row: Rect,
    (at, visible): (usize, usize),
) {
    let theme = ui.theme();
    let Some(group) = &mut form.group else {
        return;
    };
    let rows = group.rows();
    let chosen = group.at(&rows);
    group.first_row = scrolled(group.first_row, Some(chosen..=chosen), visible, rows.len());
    let at = group.first_row + at;
    let Some(choice) = rows.get(at) else {
        return;
    };
    ui.row_ground(row, at == chosen);
    ui.hits.push((row, Does::Pick(at)));
    row.take_left(2 + VALUE_AT);
    row.take_right(1);
    let check = row.take_left(2);
    if group.is_current(choice) {
        ui.put(check, "✓", theme.bold(Hue::Green));
    }
    let label = group.label(choice);
    ui.put(row, &label, theme.marked(Hue::Text, at == chosen));
}

/// One row of what a dialog says, in the style that goes with it.
enum Line {
    Text(String),
    /// The field, with its name and what is in it while it is empty.
    Field(&'static str, &'static str),
    /// Where the repository is.
    Folder,
    /// The group of the project.
    Group,
    /// One of the rows that are in view of the list of groups.
    Choice(usize),
}

/// Draws the buttons and the keys of the dialog, or that it waits for the thread.
fn last_row(
    form: &ProjectForm,
    ui: &mut Ui<'_>,
    last: Rect,
    (main, hint, hue): (Option<Button>, &str, Hue),
) {
    if form.sending {
        let waits = match form.change {
            Change::Add(_) => "Adding the project…",
            Change::Rename(_) | Change::RenameGroup(_) => "Saving…",
            Change::Remove(_) | Change::Stop(_) | Change::Start(_) | Change::RemoveGroup(_) => {
                "Asking the daemon…"
            }
        };
        ui.put(last, waits, ui.theme().bold(hue));
        return;
    }
    let cancel = Button::new(KeyCode::Esc, "esc", "cancel");
    let all: Vec<Button> = main.into_iter().chain([cancel]).collect();
    foot(ui, last, &all, hint);
}
