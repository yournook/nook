//! Drawing the dialogs about a project.

use std::iter;

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::App;
use crate::canvas::Canvas;
use crate::form_view::{VALUE_AT, WIDTH, centered, field};
use crate::may_form::{self, Focus, Part};
use crate::parts::{
    Button, Look, buttons, edge_hint, error_below_list, out_of_view, row_ground, scrolled,
};
use crate::project_form::{Change, PATH_HINT, ProjectForm, disk};
use crate::retry_stop;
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
        Change::Add => draw_add(app, &mut form, ui, screen),
        Change::Rename(_)
        | Change::Remove(_)
        | Change::Stop(_)
        | Change::Start(_)
        | Change::AllowRetries(_)
        | Change::RenameGroup(_)
        | Change::RemoveGroup(_) => draw_about(app, &mut form, ui, screen),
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
        let note = fit(&app.machine.repository(room), room);
        canvas.put(row(1).x, row(1).y, &note, theme.fg(Hue::Text));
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
    let hint = out_of_view(form.first_row, usize::from(listed), rows);
    edge_hint(canvas, frame, &hint, theme);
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
    let first = scrolled(form.first_row, Some(at..=at), visible, rows.len());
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

fn wrapped(said: &str, room: usize, style: Style) -> impl Iterator<Item = (Line, Style)> + use<> {
    let rows = wrap_words(said, room, 3).into_iter();
    rows.map(move |row| (Line::Text(row), style))
}

/// What the dialog that ends a stop says: why something is stopped, and what `follows`. `title` is
/// before the name of the project, and `verb` on the button.
fn about_end(
    form: &ProjectForm,
    theme: Theme,
    room: usize,
    (title, verb): (&str, &'static str),
    follows: &str,
) -> About {
    let text = theme.fg(Hue::Text);
    let mut lines: Vec<_> = wrapped(&form.stop, room, theme.bold(Hue::Text)).collect();
    lines.push((Line::Text(String::new()), text));
    lines.extend(wrapped(follows, room, text));
    About {
        title: format!("{title} {}", fit(&form.label, TITLE_NAME)),
        hue: Hue::Green,
        verb,
        lines,
    }
}

/// What the dialog about one project or group says. It lists the groups in at most `most`
/// rows.
fn about(app: &App, form: &ProjectForm, theme: Theme, room: usize, most: usize) -> About {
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
        let follows = "Its tasks go on in the order of the queue.";
        about_end(form, theme, room, ("Start", "start"), follows)
    } else if let Change::AllowRetries(project) = &form.change {
        let space = app.spaces.by_project(project);
        let is_stopped = space.is_some_and(|space| space.live.stop().is_some());
        let does = ("Allow the automatic retries of", "allow");
        about_end(
            form,
            theme,
            room,
            does,
            retry_stop::what_follows(is_stopped),
        )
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
                    they are. A conversation with its lead ends, and is kept.";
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
        let space = match &form.change {
            Change::Rename(project) => app.spaces.by_project(project),
            _ => None,
        };
        let told = space.and_then(|space| space.live.disk());
        let rows = disk::rows(told.map(|told| &told.all), value_room(room), app.clock);
        let rows = iter::once("disk").chain(iter::repeat("")).zip(rows);
        lines.extend(rows.map(|(name, row)| (Line::Disk(name, row), dim)));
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

/// The rows about what the lead may do. The open list of groups needs their room.
fn about_lead(form: &ProjectForm, theme: Theme) -> Vec<(Line, Style)> {
    if form.may.is_none() || form.focus() == Focus::Group {
        return Vec::new();
    }
    let text = theme.fg(Hue::Text);
    vec![
        (Line::Text(String::new()), text),
        (Line::Text(may_form::TITLE.to_owned()), text),
        (Line::May(Part::Issues), text),
        (Line::May(Part::NeedsYou), text),
        (Line::Never, theme.fg(Hue::Dim)),
    ]
}

/// The dialogs about the project or the group that is shown.
#[expect(
    clippy::too_many_lines,
    reason = "it draws one dialog from top to bottom"
)]
fn draw_about(
    app: &mut App,
    form: &mut ProjectForm,
    ui: &mut Ui<'_>,
    screen: Rect,
) -> Option<(u16, u16)> {
    let look = app.look_on_top();
    let theme = look.theme;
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
        mut lines,
    } = about(app, form, theme, room, groups);
    lines.extend(about_lead(form, theme));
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
    // What has the keys is always in view.
    while lines.len() > most
        && let Some(at) = lines.iter().rposition(|(line, _)| line.can_go())
    {
        lines.remove(at);
    }
    lines.truncate(most);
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
                    let area = value_at(frame, y);
                    if form.may.is_some() {
                        hits.push((area, Does::GroupRow(false)));
                    }
                    let at = field(&mut canvas, theme, area, &mut form.field, hint);
                    cursor = at.filter(|_| form.focus() == Focus::Name);
                }
                Line::May(part) => {
                    canvas.put(frame.x + 2, y, part.name(), *style);
                    if let Some(may) = &form.may {
                        let area = lead_at(frame, y);
                        may.draw(*part, (&mut canvas, theme), area, hits);
                    }
                }
                Line::Never => {
                    let area = lead_at(frame, y);
                    let says = fit(may_form::NEVER, area.width.into());
                    canvas.put(area.x, y, &says, *style);
                }
                Line::Group => {
                    canvas.put(frame.x + 2, y, "group", *style);
                    let at = group_row(form, &mut canvas, theme, value_at(frame, y), hits);
                    cursor = at.or(cursor);
                }
                Line::Choice(at) => {
                    let row = Rect {
                        x: frame.x + 1,
                        y,
                        width: width - 2,
                        height: 1,
                    };
                    group_choice(form, &mut canvas, look, row, (*at, groups), hits);
                }
                Line::Folder => {
                    canvas.put(frame.x + 2, y, "folder", *style);
                    let path = fit_end(&form.folder, value_room(room));
                    canvas.put(frame.x + 3 + VALUE_AT, y, &path, theme.fg(Hue::Text));
                }
                Line::Disk(name, row) => {
                    canvas.put(frame.x + 2, y, name, *style);
                    canvas.put(frame.x + 3 + VALUE_AT, y, row, theme.fg(Hue::Text));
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
    if let Some(group) = form.group.as_ref().filter(|group| group.has_keys) {
        let hint = out_of_view(group.first_row, groups, group.rows().len());
        edge_hint(canvas, frame, &hint, theme);
    }
    let hint = match (form.focus(), form.beside(true)) {
        (Focus::Name, Focus::Name) => None,
        (Focus::Name, Focus::Group) => Some("tab  group"),
        (Focus::Name, Focus::May(_)) => Some("tab  the lead"),
        (Focus::Group, Focus::May(_)) => Some("↑ ↓  choose    tab  the lead"),
        (Focus::Group, _) => Some("↑ ↓  choose    tab  name"),
        (Focus::May(_), Focus::May(_)) => Some("← →  choose    tab  next"),
        (Focus::May(_), _) => Some("← →  choose    tab  name"),
    };
    last_row(form, (canvas, look, hits), last, (Some(main), hint, hue));
    if form.sending {
        cursor = None;
    }
    cursor
}

/// How many columns the text of a row with a name has, in a dialog with `room`.
fn value_room(room: usize) -> usize {
    room.saturating_sub(usize::from(VALUE_AT) + 1)
}

/// Where the value of a row with a name is, in the dialog `frame`.
fn value_at(frame: Rect, y: u16) -> Rect {
    Rect {
        x: frame.x + 2 + VALUE_AT,
        y,
        width: frame.width.saturating_sub(4 + VALUE_AT),
        height: 1,
    }
}

/// Where the value of a row about the lead is, in the dialog `frame`.
fn lead_at(frame: Rect, y: u16) -> Rect {
    Rect {
        x: frame.x + 2 + may_form::VALUE_AT,
        y,
        width: frame.width.saturating_sub(4 + may_form::VALUE_AT),
        height: 1,
    }
}

/// The group of the project in `area`: a field that finds one while it has the keys, and else
/// what is chosen. Returns where the cursor belongs, if it is there.
fn group_row(
    form: &mut ProjectForm,
    canvas: &mut Canvas<'_>,
    theme: Theme,
    area: Rect,
    hits: &mut Vec<(Rect, Does)>,
) -> Option<(u16, u16)> {
    hits.push((area, Does::GroupRow(true)));
    let group = form.group.as_mut()?;
    if group.has_keys {
        return field(
            canvas,
            theme,
            area,
            &mut group.find,
            "find one or name a new one",
        );
    }
    canvas.fill(area, theme.ground(Hue::Surface));
    let room = usize::from(area.width.saturating_sub(2));
    let label = fit(&group.label(&group.choice()), room);
    canvas.put(area.x + 1, area.y, &label, theme.fg(Hue::Text));
    None
}

/// The row `at` of the list of groups, of which `visible` are in view. The group that the
/// project is in now has a check.
fn group_choice(
    form: &mut ProjectForm,
    canvas: &mut Canvas<'_>,
    look: Look,
    row: Rect,
    (at, visible): (usize, usize),
    hits: &mut Vec<(Rect, Does)>,
) {
    let theme = look.theme;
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
    row_ground(canvas, look, row, at == chosen);
    hits.push((row, Does::Pick(at)));
    let x = row.x + 2 + VALUE_AT;
    if group.is_current(choice) {
        canvas.put(x, row.y, "✓", theme.bold(Hue::Green));
    }
    let style = if at == chosen {
        theme.bold(Hue::Text)
    } else {
        theme.fg(Hue::Text)
    };
    let room = usize::from(row.width.saturating_sub(VALUE_AT + 5));
    canvas.put(x + 2, row.y, &fit(&group.label(choice), room), style);
}

/// One row of what a dialog says, in the style that goes with it.
enum Line {
    Text(String),
    /// The field, with its name and what is in it while it is empty.
    Field(&'static str, &'static str),
    /// Where the repository is.
    Folder,
    /// One of the rows about the disk, with its name.
    Disk(&'static str, String),
    /// The group of the project.
    Group,
    /// One of the rows that are in view of the list of groups.
    Choice(usize),
    /// What the lead may do.
    May(Part),
    /// What it never does.
    Never,
}

impl Line {
    /// Whether it only tells something, so that it can be left out on a small screen.
    fn can_go(&self) -> bool {
        matches!(
            self,
            Self::Text(_) | Self::Folder | Self::Disk(..) | Self::Never
        )
    }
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
            Change::Rename(_) | Change::RenameGroup(_) => "Saving…",
            Change::Remove(_)
            | Change::Stop(_)
            | Change::Start(_)
            | Change::AllowRetries(_)
            | Change::RemoveGroup(_) => "Asking the daemon…",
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

#[cfg(test)]
mod tests;
