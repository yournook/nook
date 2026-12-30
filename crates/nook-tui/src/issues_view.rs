//! Drawing the tabs of the dialog for a new task, and the open issues in it.

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

use crate::app::App;
use crate::form::{Form, Row};
use crate::form_view::{FIND_AT, find_row, finder, foot};
use crate::issues::Listing;
use crate::parts::{Button, columns, out_of_view, scrolled};
use crate::text::wrap;
use crate::theme::Hue;
use crate::ui::{Area as _, Does, Ui};

/// How tall the dialog with the issues is.
const HEIGHT: u16 = 19;

/// How many of its rows are not for issues.
const OTHER_ROWS: u16 = 9;

/// How wide the labels of an issue and its task are together.
const RIGHT_WIDTH: u16 = 21;

/// How many rows there are for why the issues could not be read.
const FAILURE_ROWS: usize = 6;

/// Draws the two ways to start a task in `row`. `from_issue` is whether the second one
/// is shown.
pub(crate) fn tabs(ui: &mut Ui<'_>, mut row: Rect, from_issue: bool) {
    let theme = ui.theme();
    for (name, issues) in [(" Write it ", false), (" From a GitHub issue ", true)] {
        let area = row.take_left(columns(name));
        let style = if issues == from_issue {
            theme.filled(Hue::Blue).add_modifier(Modifier::BOLD)
        } else if ui.look.is_over(area) {
            theme.ground(Hue::Hover)
        } else {
            theme.ground(Hue::Surface)
        };
        ui.canvas.fill(area, style);
        ui.put(area, name, style);
        ui.hits.push((area, Does::Tab(issues)));
        row.take_left(1);
    }
    let key = "ctrl+t";
    if columns(key) <= row.width {
        ui.put_last(&mut row, key, theme.bold(Hue::Yellow));
    }
}

/// Draws the open issues in the middle of `screen`. Returns where the cursor belongs.
pub(crate) fn draw(
    app: &App,
    form: &mut Form,
    ui: &mut Ui<'_>,
    screen: Rect,
) -> Option<(u16, u16)> {
    // The row with the projects of a group is below the field.
    let has_projects = form.rows().contains(&Row::Project);
    let rows = (HEIGHT, OTHER_ROWS + u16::from(has_projects));
    let title = app.titled("New task", None);
    let mut finder = finder(ui, screen, &title, rows, form.error.as_deref())?;
    let (ui, mut rest) = (&mut finder.ui, finder.rest);
    tabs(ui, rest.take_top(2).row(0), true);
    let find = rest.take_top(1);
    let mut place = find;
    place.take_left(FIND_AT);
    ui.hits.push((place, Does::Row(Row::Find)));
    let hint = "a word of the title, a label, or a number";
    let cursor = find_row(ui, find, Hue::Dim, &mut form.picker.find, hint);
    let is_in_projects = form.row == Some(Row::Project);
    if has_projects {
        let mut row = rest.take_top(1);
        let hue = if is_in_projects {
            Hue::Yellow
        } else {
            Hue::Dim
        };
        ui.hits.push((row, Does::Row(Row::Project)));
        ui.put(row, "in", ui.theme().marked(hue, is_in_projects));
        row.take_left(FIND_AT);
        app.draw_projects(ui, row);
    }
    rest.take_top(1);
    list(app, form, ui, rest.take_top(finder.listed));
    edge(form, ui, finder.frame, finder.listed.into());

    let verb = match &form.picker.listing {
        Some(Listing::Failed(_)) => Some("try again"),
        _ => form
            .picker
            .chosen()
            .map(|issue| match app.spaces.shown().live.open_task_of(issue) {
                Some(_) => "open its task",
                None => "next",
            }),
    };
    let next = verb.map(|verb| Button::new(KeyCode::Enter, "enter", verb).filled(Hue::Blue));
    let cancel = Button::new(KeyCode::Esc, "esc", "cancel");
    let all: Vec<Button> = next.into_iter().chain([cancel]).collect();
    let hint = if is_in_projects {
        "← → another project"
    } else {
        "↑ ↓  choose"
    };
    foot(ui, finder.last, &all, hint);
    cursor.filter(|_| form.row == Some(Row::Find))
}

/// Draws the issues that match, or why there are none.
fn list(app: &App, form: &mut Form, ui: &mut Ui<'_>, mut area: Rect) {
    let theme = ui.theme();
    let dim = theme.fg(Hue::Dim);
    let picker = &mut form.picker;
    let says = match &picker.listing {
        None | Some(Listing::Reading) => "Asking GitHub…",
        Some(Listing::Failed(error)) => {
            for line in wrap(error, area.width.into(), FAILURE_ROWS) {
                ui.put(area.take_top(1), &line, theme.bold(Hue::Red));
            }
            ui.put(area, "You can still write a task in the other tab.", dim);
            return;
        }
        Some(Listing::Listed { issues, has_more }) => match (issues.is_empty(), has_more) {
            (true, _) => "The repository has no open issue.",
            (false, false) => "No open issue matches.",
            (false, true) => "No open issue matches. Only the newest ones are listed.",
        },
    };
    let found = picker.matches();
    if found.is_empty() {
        ui.put(area, says, dim);
        return;
    }
    let visible = usize::from(area.height).max(1);
    let at = picker.at.min(found.len() - 1);
    let first = scrolled(picker.first, Some(at..=at), visible, found.len());
    let numbers = found.iter().map(|open| open.issue.number).max();
    let title_at = columns(&format!("#{} ", numbers.unwrap_or(0))).max(6);
    for ((index, open), mut row) in found.iter().enumerate().skip(first).zip(area.rows()) {
        let chosen = index == at;
        let line = around(row);
        ui.row_ground(line, chosen);
        ui.hits.push((line, Does::Pick(index)));
        let task = app.spaces.shown().live.open_task_of(&open.issue);
        let mut right = row.take_right(RIGHT_WIDTH);
        let number = format!("#{}", open.issue.number);
        let number_at = row.take_left(title_at);
        ui.put(number_at, &number, theme.marked(Hue::Yellow, chosen));
        row.take_right(1);
        let hue = if task.is_some() { Hue::Dim } else { Hue::Text };
        ui.put(row, &open.issue.title, theme.marked(hue, chosen));
        let task = task.map_or_default(|task| format!("task {}", task.id));
        ui.put_last(&mut right, &task, dim);
        right.take_right(1);
        ui.put(right, &open.labels.join(" "), theme.fg(Hue::Cyan));
    }
    (picker.at, picker.first) = (at, first);
}

/// `row` with the empty column at each side, which belongs to it when it is chosen or clicked.
pub(crate) fn around(row: Rect) -> Rect {
    Rect {
        x: row.x.saturating_sub(1),
        width: row.width + 2,
        ..row
    }
}

/// Says in the lower edge how many issues are out of view.
fn edge(form: &Form, ui: &mut Ui<'_>, frame: Rect, visible: usize) {
    let picker = &form.picker;
    let mut hint = out_of_view(picker.first, visible, picker.matches().len());
    let has_more = matches!(
        &picker.listing,
        Some(Listing::Listed { has_more: true, .. })
    );
    if has_more && !hint.is_empty() {
        hint.push_str(", and older ones on GitHub");
    }
    ui.hint(frame, &hint);
}
