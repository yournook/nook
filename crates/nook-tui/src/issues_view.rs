//! Drawing the tabs of the dialog for a new task, and the open issues in it.

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

use crate::app::App;
use crate::canvas::Canvas;
use crate::form::{Form, Row};
use crate::form_view::{WIDTH, centered, field};
use crate::issues::Listing;
use crate::number::{Numbered, link};
use crate::parts::{
    Button, Look, buttons, columns, control, edge_hint, error_below_list, out_of_view, row_ground,
    scrolled,
};
use crate::text::{fit, wrap};
use crate::theme::Hue;
use crate::ui::{Does, Ui};

/// How tall the dialog with the issues is.
const HEIGHT: u16 = 19;

/// How many of its rows are not for issues.
const OTHER_ROWS: u16 = 9;

/// How wide the box that shows whether an issue is marked is, with the space after it.
const MARK_WIDTH: u16 = 4;

/// How wide the labels of an issue and its task are together.
const RIGHT_WIDTH: u16 = 21;

/// How many rows there are for why the issues could not be read.
const FAILURE_ROWS: usize = 6;

/// Draws the two ways to start a task in `row`. `from_issue` is whether the second one
/// is shown.
pub(crate) fn tabs(
    canvas: &mut Canvas<'_>,
    look: Look,
    row: Rect,
    from_issue: bool,
    hits: &mut Vec<(Rect, Does)>,
) {
    let theme = look.theme;
    let mut x = row.x;
    for (name, issues) in [(" Write it ", false), (" From a GitHub issue ", true)] {
        let area = Rect {
            x,
            width: columns(name),
            height: 1,
            ..row
        };
        let style = if issues == from_issue {
            theme.filled(Hue::Blue).add_modifier(Modifier::BOLD)
        } else if look.is_over(area) {
            theme.ground(Hue::Hover)
        } else {
            theme.ground(Hue::Surface)
        };
        canvas.fill(area, style);
        canvas.put(x, row.y, name, style);
        hits.push((area, Does::Tab(issues)));
        x += area.width + 1;
    }
    let key = "ctrl+t";
    let at = row.right().saturating_sub(columns(key));
    if at >= x {
        canvas.put(at, row.y, key, theme.bold(Hue::Yellow));
    }
}

/// Draws the open issues in the middle of `screen`. Returns where the cursor belongs.
pub(crate) fn draw(
    app: &mut App,
    form: &mut Form,
    ui: &mut Ui<'_>,
    screen: Rect,
) -> Option<(u16, u16)> {
    let look = app.look_on_top();
    let theme = look.theme;
    let width = WIDTH.min(screen.width.saturating_sub(4));
    let height = HEIGHT.min(screen.height);
    if width < 12 || height < 4 {
        return None;
    }
    let frame = centered(screen, width, height);
    let mut ui = ui.within(frame);
    let title = app.titled("New task", None);
    ui.form(screen, frame, (&title, Hue::Blue), None);
    // The row with the projects of a group is below the field.
    let more = u16::from(form.rows().contains(&Row::Project));
    let Ui { canvas, hits, .. } = &mut ui;
    let row = |y: u16| Rect {
        x: frame.x + 2,
        y: frame.y + y,
        width: width - 4,
        height: 1,
    };
    let last = row(height - 2);
    let (error, listed) = error_below_list(
        form.error.as_deref(),
        width - 4,
        height.saturating_sub(OTHER_ROWS + more),
    );
    let errors_at = frame.y + height - 2 - u16::try_from(error.len()).unwrap_or(0);
    let mut cursor = None;
    {
        let mut canvas = canvas.within(Rect {
            height: height - 2,
            ..frame
        });
        tabs(&mut canvas, look, row(1), true, hits);
        canvas.put(frame.x + 2, frame.y + 3, "find", theme.fg(Hue::Dim));
        let find = Rect {
            x: frame.x + 7,
            width: width - 9,
            ..row(3)
        };
        hits.push((find, Does::Row(Row::Find)));
        if height > 5 {
            let hint = "a word of the title, a label, or a number";
            let at = field(&mut canvas, theme, find, &mut form.picker.find, hint);
            cursor = at.filter(|_| form.row == Some(Row::Find));
        }
        if more > 0 {
            let has_the_keys = form.row == Some(Row::Project);
            let style = if has_the_keys {
                theme.bold(Hue::Yellow)
            } else {
                theme.fg(Hue::Dim)
            };
            hits.push((row(4), Does::Row(Row::Project)));
            canvas.put(frame.x + 2, frame.y + 4, "in", style);
            let projects = Rect {
                y: frame.y + 4,
                ..find
            };
            app.draw_projects(&mut canvas, look, projects, hits);
        }
        let area = Rect {
            height: listed,
            ..row(5 + more)
        };
        list(app, form, &mut canvas, look, area, hits);
        let style = theme.bold(Hue::Red);
        for (line, y) in error.iter().zip(errors_at..) {
            canvas.put(frame.x + 2, y, line, style);
        }
    }
    edge(form, canvas, frame, look, usize::from(listed));

    let marked = form.review.marked.len();
    let verb = match &form.picker.listing {
        _ if marked > 0 => Some("next"),
        Some(Listing::Failed(_)) => Some("try again"),
        _ => form.picker.chosen().map(|issue| match app.task_of(issue) {
            Some(_) => "open its task",
            None => "next",
        }),
    };
    let next = verb.map(|verb| Button::new(KeyCode::Enter, "enter", verb).filled(Hue::Blue));
    let mark = Button::new(control('s'), "ctrl+s", "mark several");
    let mark = form.picker.chosen().map(|_| mark);
    let cancel = Button::new(KeyCode::Esc, "esc", "cancel");
    let all: Vec<Button> = next.into_iter().chain(mark).chain([cancel]).collect();
    let used = buttons(canvas, look, last, &all, hits);
    let hint = match marked {
        _ if form.row == Some(Row::Project) => "← → another project".to_owned(),
        0 => "↑ ↓  choose".to_owned(),
        _ => format!("{marked} marked"),
    };
    let hint = fit(&hint, usize::from(last.width.saturating_sub(used + 1)));
    canvas.put(last.x + used + 1, last.y, &hint, theme.fg(Hue::Dim));
    cursor
}

/// Draws the issues that match, or why there are none.
fn list(
    app: &mut App,
    form: &mut Form,
    canvas: &mut Canvas<'_>,
    look: Look,
    area: Rect,
    hits: &mut Vec<(Rect, Does)>,
) {
    let theme = look.theme;
    let dim = theme.fg(Hue::Dim);
    let room = usize::from(area.width);
    let mut canvas = canvas.within(Rect {
        x: area.x.saturating_sub(1),
        width: area.width + 2,
        ..area
    });
    let picker = &mut form.picker;
    let says = match &picker.listing {
        None | Some(Listing::Reading) => "Asking GitHub…",
        Some(Listing::Failed(error)) => {
            let lines = wrap(error, room, FAILURE_ROWS);
            let mut y = area.y;
            for line in &lines {
                canvas.put(area.x, y, line, theme.bold(Hue::Red));
                y += 1;
            }
            let rest = "You can still write a task in the other tab.";
            canvas.put(area.x, y, &fit(rest, room), dim);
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
        canvas.put(area.x, area.y, &fit(says, room), dim);
        return;
    }
    let visible = usize::from(area.height).max(1);
    let at = picker.at.min(found.len() - 1);
    let first = scrolled(picker.first, Some(at..=at), visible, found.len());
    let numbers = found.iter().map(|open| open.issue.number).max();
    let number_at = area.x + MARK_WIDTH;
    let title_at = MARK_WIDTH + columns(&format!("#{} ", numbers.unwrap_or(0))).max(6);
    let right_at = area.right().saturating_sub(RIGHT_WIDTH);
    for (index, (open, y)) in found
        .iter()
        .zip(0..)
        .skip(first)
        .zip(area.y..area.bottom())
        .map(|((open, index), y)| (index, (open, y)))
    {
        let chosen = index == at;
        let line = Rect {
            x: area.x - 1,
            y,
            width: area.width + 2,
            height: 1,
        };
        row_ground(&mut canvas, look, line, chosen);
        hits.push((line, Does::Pick(index)));
        let task = app.task_of(&open.issue);
        let style = |hue| {
            if chosen {
                theme.bold(hue)
            } else {
                theme.fg(hue)
            }
        };
        let number = open.issue.number;
        let is_marked = form.review.marked.contains(&number);
        // One that has a task cannot be marked.
        if is_marked || task.is_none() {
            let mark = if is_marked { "[x]" } else { "[ ]" };
            canvas.put(area.x, y, mark, style(Hue::Text));
            let width = MARK_WIDTH;
            hits.push((Rect { width, ..line }, Does::Mark(number)));
        }
        let number = format!("#{number}");
        canvas.put(number_at, y, &number, style(Hue::Yellow));
        let listed = Numbered::Listed(open.issue.clone());
        link(&mut canvas, look, (number_at, y, &number), &listed, hits);
        let hue = if task.is_some() { Hue::Dim } else { Hue::Text };
        let title_room = right_at.saturating_sub(area.x + title_at + 1);
        let title = fit(&open.issue.title, usize::from(title_room));
        canvas.put(area.x + title_at, y, &title, style(hue));
        let task = task.map_or(String::new(), |id| format!("task {id}"));
        let label_room = RIGHT_WIDTH.saturating_sub(columns(&task) + 1);
        let labels = fit(&open.labels.join(" "), usize::from(label_room));
        if right_at > area.x + title_at {
            canvas.put(right_at, y, &labels, theme.fg(Hue::Cyan));
            canvas.put(area.right() - columns(&task), y, &task, dim);
        }
    }
    (picker.at, picker.first) = (at, first);
}

/// Says in the lower edge how many issues are out of view.
fn edge(form: &Form, canvas: &mut Canvas<'_>, frame: Rect, look: Look, visible: usize) {
    let picker = &form.picker;
    let mut hint = out_of_view(picker.first, visible, picker.matches().len());
    let has_more = matches!(
        &picker.listing,
        Some(Listing::Listed { has_more: true, .. })
    );
    if has_more && !hint.is_empty() {
        hint.push_str(", and older ones on GitHub");
    }
    edge_hint(canvas, frame, &hint, look.theme);
}
