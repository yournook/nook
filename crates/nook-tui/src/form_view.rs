//! Drawing the dialogs that ask before something is done.

use nook_client::text::one_line;
use nook_core::event::SignalKind;
use nook_core::fix::{Fault, FixPlan};
use nook_core::pull_request::{MergeMethod, reviews_said};
use nook_core::status::TaskDetails;
use nook_core::task::{Task, TaskId};
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use crate::action::Action;
use crate::app::App;
use crate::by_hand;
use crate::canvas::Canvas;
use crate::card::title;
use crate::details::{fit_about, kind_of, was_looked_at};
use crate::field::Field;
use crate::form::{Form, Known, Purpose, Row, sentence};
use crate::input::Top;
use crate::issues::Way;
use crate::issues_view;
use crate::keys::fill;
use crate::no_resume;
use crate::number::{Numbered, link};
use crate::parts::{Button, Look, buttons, columns, edge_hint, out_of_view};
use crate::prompt_form;
use crate::rerun_ci;
use crate::resume_view::{self, Drawn};
use crate::review_view;
use crate::schedule_view;
use crate::text::{fit, fit_end, width, wrap, wrap_words};
use crate::theme::{Hue, Theme};
use crate::ui::{Does, Ui};

/// How wide a dialog is at most.
pub(crate) const WIDTH: u16 = 76;

/// Where the value of a row with a name begins.
pub(crate) const VALUE_AT: u16 = 8;

/// The same in a dialog with a row for the priority, whose name is longer.
const VALUE_AT_LONG: u16 = 10;

/// How many rows an error has at least.
const ERROR_ROWS: usize = 3;

/// How many rows there are for what a pull request lacks.
const MISSING_ROWS: usize = 6;

/// How many rows what the agent gets for a fix has at most.
const EVIDENCE_ROWS: usize = 3;

/// The frame of a dialog of this size in the middle of `screen`.
pub(crate) fn centered(screen: Rect, width: u16, height: u16) -> Rect {
    Rect {
        x: screen.x + (screen.width - width) / 2,
        y: screen.y + (screen.height - height) / 2,
        width,
        height,
    }
}

/// What a dialog says above its field.
#[derive(Default)]
struct Says {
    title: String,
    before: Vec<(String, Style)>,
    /// The reasons, which scroll if there is no room for all of them.
    reasons: Vec<(String, Style)>,
    after: Vec<(String, Style)>,
}

/// Draws the open dialog of `app` in the middle of `screen`. Returns where the
/// cursor belongs, if it has a field.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<(u16, u16)> {
    // Another window can cover what this one says.
    let is_on_top = app.top() == Top::Form;
    let mut form = app.form.take()?;
    let places = ui.hits.len();
    let cursor = if form.schedule.list.is_some() {
        schedule_view::draw(app, &mut form, ui, screen)
    } else if form.way == Way::Pick {
        issues_view::draw(app, &mut form, ui, screen)
    } else if form.way == Way::Review {
        review_view::draw(app, &mut form, ui, screen);
        None
    } else {
        draw_form(app, &mut form, ui, screen)
    };
    // Without room for a dialog, nothing was shown, and it has no places.
    form.review.is_shown =
        form.way == Way::Review && !form.review.is_reading && ui.hits.len() > places;
    let says_it = is_on_top
        && form.schedule.list.is_none()
        && form.way != Way::Pick
        && ui.hits.len() > places;
    form.said = app.said_in(&form).filter(|_| says_it);
    let task = form.task().filter(|_| ui.hits.len() > places);
    form.pull_request.plan.set_drawn(task.is_some());
    form.merge.plan.set_drawn(task.is_some());
    form.fix.plan.set_drawn(task.is_some());
    form.resume.possible.set_drawn(task.is_some());
    form.issue.draft.set_drawn(task.is_some());
    form.shown = task
        .filter(|&task| matches!(app.known(task), Known::Results(_)))
        .and_then(|task| app.reading_of(task))
        .map(|reading| reading.revision);
    let named = app.takes_over(&form).filter(|_| task.is_some());
    form.take_over.drawn = named.map(|found| found.commit.clone());
    app.form = Some(form);
    cursor
}

/// Returns where the cursor belongs, if the dialog has room and a field.
#[expect(clippy::too_many_lines, reason = "it lays out every part of a dialog")]
fn draw_form(app: &mut App, form: &mut Form, ui: &mut Ui<'_>, screen: Rect) -> Option<(u16, u16)> {
    let look = app.look_on_top();
    let theme = look.theme;
    let (hue, _) = main_button(app, form);
    let frame_width = WIDTH.min(screen.width.saturating_sub(4));
    let room = usize::from(frame_width.saturating_sub(4));
    if room < 8 {
        return None;
    }
    let says = says(app, form, theme, room);
    let field_rows = field_rows(form, frame_width);
    let more_rows = match form.rows() {
        // Its agent has a row, but cannot be chosen.
        [Row::Text] if matches!(form.purpose, Purpose::Act(Action::Resume, _)) => {
            resume_view::ROWS_BELOW
        }
        // There is no field above it.
        [Row::Method] => 1,
        [Row::Priority, Row::After] => 2,
        [] | [_] => 0,
        all => u16::try_from(all.len()).unwrap_or(0),
    };
    let len = |lines: usize| u16::try_from(lines).unwrap_or(u16::MAX);
    // The error has the rows that the reasons and the field can do without.
    let least = match says.reasons.len() {
        0 => field_rows.min(1),
        _ => field_rows + 1,
    };
    let least = len(says.before.len() + says.after.len()) + more_rows + 4 + least;
    let error_rows = usize::from(screen.height.saturating_sub(least)).max(ERROR_ROWS);
    let error = match &app.said_in(form) {
        Some(error) => wrap(error, room, error_rows),
        None => vec![String::new()],
    };
    // The border, an empty row, the error, and the buttons.
    let fixed = len(says.before.len() + says.after.len() + error.len()) + more_rows + 4;
    let most = screen.height.saturating_sub(fixed);
    let field_rows = match says.reasons.len() {
        0 => field_rows.min(most.max(1)),
        _ => field_rows,
    };
    let shown = len(says.reasons.len()).min(most.saturating_sub(field_rows).max(1));
    let height = (fixed + field_rows + shown).min(screen.height);
    let frame = centered(screen, frame_width, height);
    let mut ui = ui.within(frame);
    let number = numbered(app, form);
    let title = app.titled(&says.title, form.task());
    ui.form(screen, frame, (&title, hue), number.as_ref());
    let Ui { canvas, hits, .. } = &mut ui;

    let row = |y: u16, height: u16| Rect {
        x: frame.x + 2,
        y,
        width: frame.width - 4,
        height,
    };
    let buttons_at = frame.bottom().saturating_sub(2);
    let errors_at = buttons_at.saturating_sub(len(error.len()));
    let mut cursor = None;
    let hidden = says.reasons.len().saturating_sub(usize::from(shown));
    {
        let mut canvas = canvas.within(Rect {
            y: frame.y + 1,
            height: errors_at.saturating_sub(frame.y + 1),
            ..frame
        });
        let mut y = frame.y + 1;
        for (line, style) in &says.before {
            canvas.put(frame.x + 2, y, line, *style);
            // Another line can have a title that a person wrote.
            let names_it = line.starts_with(FROM_ISSUE) || line.starts_with(INTO_NUMBER);
            if let Some(number) = number.as_ref().filter(|_| names_it) {
                let line = (frame.x + 2, y, line.as_str());
                link(&mut canvas, look, line, number, hits);
            }
            y += 1;
        }
        if form.purpose == Purpose::New {
            let tabs = row(frame.y + 1, 1);
            issues_view::tabs(&mut canvas, look, tabs, form.way != Way::Write, hits);
        }
        if form.rows().contains(&Row::Title) {
            cursor = title_row(form, &mut canvas, theme, row(y, 1), hits);
            y += 2;
        }
        form.scroll = form.scroll.min(hidden);
        let visible = says.reasons.iter().skip(form.scroll);
        let visible = visible.take(usize::from(shown));
        for (line, style) in visible.chain(&says.after) {
            canvas.put(frame.x + 2, y, line, *style);
            y += 1;
        }
        if field_rows > 0 {
            let area = row(y, field_rows);
            hits.push((area, Does::Row(Row::Text)));
            let has_the_keys = form.row == Some(Row::Text);
            let at = field(&mut canvas, theme, area, &mut form.text, "");
            cursor = at.filter(|_| has_the_keys).or(cursor);
            y += field_rows + 1;
        }
        let below = Rect {
            height: errors_at.saturating_sub(y),
            ..row(y, 1)
        };
        if matches!(form.purpose, Purpose::Act(Action::Resume, _)) {
            resume_view::agent(form, &mut canvas, theme, below);
        }
        cursor = named_rows(app, form, &mut canvas, look, below, hits).or(cursor);
    }
    let hint = out_of_view(form.scroll, usize::from(shown), says.reasons.len());
    edge_hint(canvas, frame, &hint, theme);
    for (line, y) in error.iter().zip(errors_at..) {
        canvas.put(frame.x + 2, y, line, theme.bold(Hue::Red));
    }
    last_row(app, form, (canvas, look, hits), row(buttons_at, 1));
    if form.sending {
        cursor = None;
    }
    cursor
}

/// The pull request or the issue whose number the dialog names.
fn numbered(app: &App, form: &Form) -> Option<Numbered> {
    if let Way::Issue(issue) = &form.way {
        return Some(Numbered::Listed(issue.clone()));
    }
    Numbered::pull_request_of(app.spaces.shown().live.task(form.task()?)?)
}

/// The title of an issue, above its text, in `area`. Returns where the cursor belongs,
/// if the title has the keys.
fn title_row(
    form: &mut Form,
    canvas: &mut Canvas<'_>,
    theme: Theme,
    area: Rect,
    hits: &mut Vec<(Rect, Does)>,
) -> Option<(u16, u16)> {
    hits.push((area, Does::Row(Row::Title)));
    let has_the_keys = form.row == Some(Row::Title);
    let style = if has_the_keys {
        theme.bold(Hue::Yellow)
    } else {
        theme.fg(Hue::Text)
    };
    canvas.put(area.x, area.y, "title", style);
    let value = Rect {
        x: area.x + VALUE_AT,
        width: area.width.saturating_sub(VALUE_AT),
        ..area
    };
    let at = field(canvas, theme, value, &mut form.issue.title, "");
    at.filter(|_| has_the_keys)
}

/// How the lines begin that name an issue or a pull request.
const FROM_ISSUE: &str = "From issue #";
const INTO_NUMBER: &str = "into      #";

/// What is above the field for the note of a dropped task.
const WHY: &str = "Why, if you want to keep a note";

/// How many rows there are to type in, in a dialog of this width, if the screen has room
/// for them.
fn field_rows(form: &Form, frame_width: u16) -> u16 {
    match form.purpose {
        Purpose::New => 7,
        Purpose::Act(Action::Resume | Action::Retry, _) if !form.rows().is_empty() => {
            resume_view::FIELD_ROWS
        }
        Purpose::Act(Action::Prompt, _) => resume_view::FIELD_ROWS,
        Purpose::Act(Action::Fix, _) if form.fix.edits => 7,
        Purpose::Act(Action::Reject, _) => 3,
        Purpose::Act(Action::Recheck, _) if form.more_time => 3,
        Purpose::Act(Action::Approve | Action::Close | Action::Drop, _) => 1,
        Purpose::Act(Action::PullRequest, _) => u16::from(!form.rows().is_empty()),
        // All of the text, as far as the screen has room.
        Purpose::Issue(_) if !form.rows().is_empty() => {
            // The border, and the space beside the field and in it, take 6 columns.
            let rows = form.text.height(frame_width.saturating_sub(6));
            u16::try_from(rows).unwrap_or(u16::MAX)
        }
        Purpose::Act(
            Action::Stop
            | Action::Change
            | Action::Fix
            | Action::RerunCi
            | Action::Resume
            | Action::Retry
            | Action::NoResume
            | Action::Update
            | Action::Recheck
            | Action::Merge,
            _,
        )
        | Purpose::Issue(_) => 0,
    }
}

/// Draws the rows of `form` that have a name, from the top of `rows` on. Returns where
/// the cursor belongs, if it is in one of them.
fn named_rows(
    app: &App,
    form: &mut Form,
    canvas: &mut Canvas<'_>,
    look: Look,
    rows: Rect,
    hits: &mut Vec<(Rect, Does)>,
) -> Option<(u16, u16)> {
    let theme = look.theme;
    let mut cursor = None;
    // The title of an issue is above its text.
    let named = form.rows().iter();
    let named = named.filter(|row| !matches!(row, Row::Text | Row::Title));
    let value_at = if form.rows().contains(&Row::Priority) {
        VALUE_AT_LONG
    } else {
        VALUE_AT
    };
    for (y, &which) in (rows.y..).zip(named) {
        let area = Rect {
            y,
            height: 1,
            ..rows
        };
        hits.push((area, Does::Row(which)));
        let name = match which {
            Row::Text | Row::Talk | Row::Find | Row::Title => "",
            Row::Draft if form.pull_request.draft => "[x] Open it as a draft",
            Row::Draft => "[ ] Open it as a draft",
            Row::Method => "how",
            Row::Project => "project",
            Row::Agent => "agent",
            Row::Branch => "branch",
            Row::Scope => "scope",
            Row::Priority => "priority",
            Row::After => "after",
        };
        let has_the_keys = form.row == Some(which);
        let style = if has_the_keys {
            theme.bold(Hue::Yellow)
        } else {
            theme.fg(Hue::Text)
        };
        canvas.put(area.x, y, name, style);
        let value = Rect {
            x: area.x + value_at,
            width: area.width.saturating_sub(value_at),
            ..area
        };
        let at = match which {
            Row::Branch => {
                let name = match form.suggested.as_str() {
                    "" => "nook/<id>",
                    name => name,
                };
                let hint = format!("{name}, unless you name one");
                field(canvas, theme, value, &mut form.branch, &hint)
            }
            Row::Scope => {
                let hint = "any file, or patterns: src/** docs/*.md";
                field(canvas, theme, value, &mut form.scope, hint)
            }
            // The title of an issue is drawn above its text.
            Row::Draft | Row::Title => None,
            Row::Talk => {
                let mark = if form.talks { "[x]" } else { "[ ]" };
                let text = format!("{mark} Talk with the agent instead of letting it work alone");
                let room = usize::from(area.width);
                canvas.put(area.x, y, &fit(&text, room), style);
                None
            }
            Row::Project => {
                app.draw_projects(canvas, look, value, hits);
                None
            }
            Row::Method => {
                methods(form, canvas, look, value, hits);
                None
            }
            Row::Priority => {
                schedule_view::priorities(form, canvas, look, value, hits);
                None
            }
            Row::After => {
                schedule_view::earlier(app, form, canvas, look, value);
                None
            }
            Row::Text | Row::Agent | Row::Find => {
                agents(app, form, canvas, look, value, hits);
                None
            }
        };
        if has_the_keys {
            cursor = at;
        }
    }
    cursor
}

/// Draws the buttons and the keys of the dialog, or that it waits for the daemon.
fn last_row(
    app: &mut App,
    form: &Form,
    (canvas, look, hits): (&mut Canvas<'_>, Look, &mut Vec<(Rect, Does)>),
    last: Rect,
) {
    let theme = look.theme;
    let (hue, verb) = main_button(app, form);
    if form.sending {
        let waits = match form.purpose {
            Purpose::Act(Action::Stop, _) => "Waiting until it has ended…",
            Purpose::Act(Action::PullRequest, _) => "Pushing…",
            Purpose::Act(Action::Merge, _) => "Merging…",
            Purpose::Act(Action::Close, _) => "Closing…",
            Purpose::Act(Action::RerunCi, _) => "Asking GitHub…",
            Purpose::Issue(_) => "Opening the issue…",
            _ => "Asking the daemon…",
        };
        canvas.put(last.x, last.y, waits, theme.bold(hue));
    } else {
        let resumes = matches!(form.purpose, Purpose::Act(Action::Resume, _));
        let enter = Button::new(KeyCode::Enter, "enter", verb);
        let mut all = if resumes && form.resume.has_no_way() {
            Vec::new()
        } else if resumes && form.waits_for_plan() {
            // The cancel button stays where it is, so that a click on it starts nothing.
            vec![enter.dimmed()]
        } else {
            vec![enter.filled(hue)]
        };
        if matches!(form.purpose, Purpose::Act(Action::Fix, _)) && !form.fix.edits {
            all.extend(fix_buttons(app, form));
        }
        if app.leads_to_recheck(form) {
            all.push(Button::new(KeyCode::Char('g'), "g", "the gates instead"));
        }
        if !app.given_up(form).is_empty() {
            all.push(Button::new(KeyCode::Char('x'), "x", "do not wait"));
            all.push(Button::new(KeyCode::Char('D'), "D", "drop this too"));
        }
        let leave = if all.is_empty() { "close" } else { "cancel" };
        all.push(Button::new(KeyCode::Esc, "esc", leave));
        let used = buttons(canvas, look, last, &all, hits);
        let hint = hint(app, form);
        let room = usize::from(last.width.saturating_sub(used + 1));
        let hint = fit(&hint, room);
        canvas.put(last.x + used + 1, last.y, &hint, theme.fg(Hue::Dim));
    }
}

/// What else the dialog for a fix leads to.
fn fix_buttons(app: &App, form: &Form) -> Vec<Button> {
    let mut all = Vec::new();
    if form.fix.plan.plan().is_some() {
        all.push(Button::new(KeyCode::Char('e'), "e", "edit"));
    }
    all.push(Button::new(KeyCode::Char('i'), "i", "talk"));
    if app.can_run_as_asked(form) {
        all.push(Button::new(KeyCode::Char('f'), "f", "run as asked"));
    }
    if form.is_about_closed() {
        all.push(Button::new(KeyCode::Char('D'), "D", "drop"));
    }
    all
}

/// The color of a dialog, and what its main button says.
fn main_button(app: &App, form: &Form) -> (Hue, &'static str) {
    match form.purpose {
        Purpose::New => (Hue::Blue, "start"),
        Purpose::Act(action, task) => {
            let verb = match action {
                Action::Fix | Action::Resume | Action::Merge if form.lacks_something() => {
                    "try again"
                }
                Action::Close => "close it",
                Action::RerunCi => "run CI again",
                Action::Prompt => prompt_form::main_verb(form),
                Action::NoResume => "do not resume",
                Action::Fix if form.is_about_closed() => "do it again",
                Action::PullRequest => match &form.pull_request.plan.said {
                    Some(Err(_)) => "try again",
                    Some(Ok(plan)) if plan.target.pull_request.is_some() => "push",
                    _ => "push and open",
                },
                Action::Drop if is_cancelled(app, task) => "cancel it",
                other => other.name(),
            };
            (action.hue(), verb)
        }
        Purpose::Issue(_) if form.lacks_something() => (Hue::Green, "try again"),
        Purpose::Issue(_) => (Hue::Green, "open issue"),
    }
}

fn is_cancelled(app: &App, task: TaskId) -> bool {
    app.spaces
        .shown()
        .live
        .task(task)
        .is_some_and(Task::never_ran)
}

/// The keys of the row that has them, after the buttons.
fn hint(app: &App, form: &Form) -> String {
    let next = if form.rows().len() > 1 {
        "tab next"
    } else {
        ""
    };
    match form.row {
        Some(Row::Agent) => format!("← → another agent  {next}"),
        Some(Row::Project) => format!("← → another project  {next}"),
        Some(Row::Method) => "← → another way".to_owned(),
        Some(Row::Priority) => format!("← → another one  {next}"),
        Some(Row::After) => format!("space lists the tasks  {next}"),
        Some(Row::Talk | Row::Draft) => format!("space changes it  {next}"),
        Some(Row::Text) if !form.purpose.has_one_line() => {
            format!("{} new line  {next}", app.keyboard.new_line())
        }
        _ => next.to_owned(),
    }
}

/// A field on its own background, with `hint` in it while it is empty.
pub(crate) fn field(
    canvas: &mut Canvas<'_>,
    theme: Theme,
    area: Rect,
    field: &mut Field,
    hint: &str,
) -> Option<(u16, u16)> {
    canvas.fill(area, theme.ground(Hue::Surface));
    let inner = Rect {
        x: area.x + 1,
        width: area.width.saturating_sub(2),
        ..area
    };
    if field.text().is_empty() {
        let hint = fit(hint, usize::from(inner.width));
        canvas.put(inner.x, inner.y, &hint, theme.fg(Hue::Dim));
    }
    field.draw(canvas, inner, &theme)
}

/// The agents to choose from. The marked one is always in view.
pub(crate) fn agents(
    app: &App,
    form: &Form,
    canvas: &mut Canvas<'_>,
    look: Look,
    area: Rect,
    hits: &mut Vec<(Rect, Does)>,
) {
    let theme = look.theme;
    let names = match &form.agents {
        Some(Ok(names)) => names,
        Some(Err(error)) => {
            let error = fit(error, usize::from(area.width));
            canvas.put(area.x, area.y, &error, theme.fg(Hue::Red));
            return;
        }
        None => {
            canvas.put(area.x, area.y, "reading nook.toml…", theme.fg(Hue::Dim));
            return;
        }
    };
    let last = app.last_agent(form);
    let marked = form.agent(last.as_deref());
    let at = names.iter().position(|name| Some(name.as_str()) == marked);
    let does = |index: usize| Does::Agent(names[index].clone());
    chips(canvas, look, area, (names, at), does, hits);
}

/// The `names` to choose from. The marked one, which is at `at`, is always in view. `does` is
/// what a click on one does.
pub(crate) fn chips(
    canvas: &mut Canvas<'_>,
    look: Look,
    area: Rect,
    (names, at): (&[impl AsRef<str>], Option<usize>),
    does: impl Fn(usize) -> Does,
    hits: &mut Vec<(Rect, Does)>,
) {
    let widest = usize::from(area.width.saturating_sub(2));
    let chips: Vec<String> = names
        .iter()
        .map(|name| format!(" {} ", fit(name.as_ref(), widest)))
        .collect();
    let mut first = 0;
    let up_to_marked = |first: usize| -> usize {
        let end = at.unwrap_or(0) + 1;
        chips[first..end].iter().map(|chip| width(chip) + 1).sum()
    };
    while first < at.unwrap_or(0) && up_to_marked(first) > usize::from(area.width) + 1 {
        first += 1;
    }
    let mut x = area.x;
    for (index, chip) in chips.iter().enumerate().skip(first) {
        let chip_area = Rect {
            x,
            width: columns(chip),
            ..area
        };
        if chip_area.right() > area.right() {
            break;
        }
        draw_chip(canvas, look, chip_area, chip, Some(index) == at);
        hits.push((chip_area, does(index)));
        x += chip_area.width + 1;
    }
}

/// Draws one of several things to choose from in `area`.
pub(crate) fn draw_chip(
    canvas: &mut Canvas<'_>,
    look: Look,
    area: Rect,
    chip: &str,
    is_marked: bool,
) {
    let theme = look.theme;
    let style = if is_marked {
        theme.filled(Hue::Blue).add_modifier(Modifier::BOLD)
    } else if look.is_over(area) {
        theme.ground(Hue::Hover).add_modifier(Modifier::BOLD)
    } else {
        theme.ground(Hue::Surface)
    };
    canvas.fill(area, style);
    canvas.put(area.x, area.y, chip, style);
}

/// How a pull request is merged, as GitHub calls it.
fn method_name(method: MergeMethod) -> &'static str {
    match method {
        MergeMethod::Merge => "merge commit",
        MergeMethod::Squash => "squash",
        MergeMethod::Rebase => "rebase",
    }
}

/// The ways to merge to choose from, which fit into every dialog.
fn methods(
    form: &Form,
    canvas: &mut Canvas<'_>,
    look: Look,
    area: Rect,
    hits: &mut Vec<(Rect, Does)>,
) {
    let marked = form.merge.at();
    let mut x = area.x;
    for (index, &method) in form.merge.methods().iter().enumerate() {
        let chip = format!(" {} ", method_name(method));
        let chip_area = Rect {
            x,
            width: columns(&chip),
            ..area
        };
        draw_chip(canvas, look, chip_area, &chip, index == marked);
        hits.push((chip_area, Does::Method(method)));
        x += chip_area.width + 1;
    }
}

/// What the dialog of a recheck says about the gates that did not finish.
const MORE_TIME: [&str; 3] = [
    "They run again on the same commit with these limits,",
    "and go on from where they stopped if they can.",
    "The other gates keep their results. nook.toml stays.",
];

/// [`unfinished`] for `task`, once its results are read.
fn unfinished_of(app: &App, task: TaskId) -> Vec<String> {
    match app.known(task) {
        Known::Results(results) => unfinished(&results.details),
        Known::Reading | Known::Failed(_) => Vec::new(),
    }
}

/// A sentence for each gate of the run that decides the state of the task that did not
/// finish within its limit.
fn unfinished(details: &TaskDetails) -> Vec<String> {
    let run = details.checked_run();
    let checks = details.checks.iter().filter(|check| check.run == run);
    checks
        .filter_map(|check| {
            let why = check.result.did_not_finish()?;
            Some(format!("{} {why}.", check.result.name))
        })
        .collect()
}

/// What the dialog that closes a pull request says above the field for the reason.
const CLOSES: [&str; 4] = [
    "It is closed on GitHub and not merged.",
    "The task, its worktree, and its branches stay.",
    "",
    "Why, if you want a comment there that says so",
];

/// What the dialog for a new task says.
fn new_task(form: &Form, theme: Theme, room: usize) -> Says {
    let (title, ask) = match &form.way {
        Way::Issue(issue) => (
            format!("New task for issue #{}", issue.number),
            format!("{FROM_ISSUE}{}. Change the text as you like.", issue.number),
        ),
        Way::Write | Way::Pick | Way::Review => (
            "New task".to_owned(),
            "What should the agent do?".to_owned(),
        ),
    };
    // The tabs are in the first row.
    let rows = [String::new(), String::new(), fit(&ask, room)];
    Says {
        title,
        before: rows.map(|row| (row, theme.fg(Hue::Text))).into(),
        ..Says::default()
    }
}

#[expect(clippy::too_many_lines, reason = "it has the text of every dialog")]
fn says(app: &App, form: &Form, theme: Theme, room: usize) -> Says {
    let text = theme.fg(Hue::Text);
    let dim = theme.fg(Hue::Dim);
    let mut says = Says::default();
    let (action, task) = match form.purpose {
        Purpose::New => return new_task(form, theme, room),
        Purpose::Act(Action::PullRequest, task) => {
            return pull_request(app, form, task, theme, room);
        }
        Purpose::Act(Action::Merge, task) => return merge(form, task, theme, room),
        Purpose::Act(Action::Fix, task) => return fix(form, task, theme, room),
        Purpose::Issue(task) => return issue(app, form, task, theme, room),
        Purpose::Act(action, task) => (action, task),
    };
    let overview = app.spaces.shown().live.task(task);
    let name = overview.map_or("", title);
    says.before.push((fit(name, room), theme.bold(Hue::Text)));
    says.before.push((String::new(), text));
    let drawn = |overview| Drawn {
        app,
        overview,
        theme,
        room,
    };
    // Each line fits into the widest dialog.
    let mut line = |line: &str, style: Style| says.before.push((fit(line, room), style));
    match action {
        Action::Approve => {
            says.title = format!("Approve task {task}?");
            approval(app, task, theme, room, &mut says);
        }
        Action::Reject => {
            says.title = format!("Reject task {task}");
            line(
                "What is wrong? You can run the task again afterwards.",
                text,
            );
        }
        Action::Stop => {
            says.title = format!("Stop task {task}?");
            line(
                "Every process of the task is stopped. The worktree stays.",
                text,
            );
        }
        Action::Change => {
            says.title = format!("Change when task {task} starts");
            for (said, style) in schedule_view::says(app, form, theme) {
                line(&said, style);
            }
        }
        Action::Prompt => {
            says.title = overview.map_or_default(|it| prompt_form::title(form, it));
            let (now, keys) = (app.now(), app.settings.keys());
            let lines = overview.map(|it| prompt_form::says(form, it, now, theme, room, keys));
            says.before.extend(lines.into_iter().flatten());
        }
        Action::NoResume => {
            says.title = no_resume::title(task);
            let keys = app.settings.keys();
            for said in overview.map_or_default(|it| no_resume::says(it, app.now(), keys)) {
                line(&said, text);
            }
        }
        Action::Retry => {
            says.title = format!("Retry task {task}?");
            let drawn = overview.map(drawn);
            says.before
                .extend(drawn.into_iter().flat_map(|it| it.retry(form)));
        }
        Action::Resume => {
            says.title = if form.resume.has_no_way() {
                format!("Task {task} cannot be resumed")
            } else {
                format!("Resume task {task}?")
            };
            let drawn = overview.map(drawn);
            says.before
                .extend(drawn.into_iter().flat_map(|it| it.resume(form)));
        }
        Action::RerunCi => {
            says.title = format!("Run the checks of task {task} on GitHub again?");
            for said in overview.map_or_default(rerun_ci::says) {
                line(&said, text);
            }
        }
        Action::Update => {
            says.title = format!("Bring the new changes into task {task}?");
            line("What the tasks that it needs have now is merged", text);
            line("into its branch, and the gates run again.", text);
            line("The agent does not run.", text);
        }
        Action::Recheck if form.more_time => {
            says.title = format!("Give task {task} more time?");
            for gate in unfinished_of(app, task) {
                line(&gate, text);
            }
            for said in MORE_TIME {
                line(said, text);
            }
            line("An empty field runs every gate again instead.", dim);
        }
        Action::Recheck if let Some(found) = app.takes_over(form) => {
            says.title = overview.map_or_default(by_hand::title);
            for (said, hue) in by_hand::says(found, app.worktree_now(form)) {
                line(&said, theme.fg(hue));
            }
        }
        Action::Recheck => {
            says.title = format!("Check task {task} again?");
            line("The gates run again on the same commit.", text);
            line("The agent does not run.", text);
            match app.known(task) {
                Known::Reading => line("Reading which gates did not finish…", dim),
                Known::Failed(why) => {
                    let why = format!("The gates that did not finish could not be read: {why}");
                    line(&why, theme.bold(Hue::Red));
                }
                Known::Results(_) => {}
            }
        }
        Action::Close => {
            says.title = format!("Close pull request #{}", form.closes.unwrap_or(0));
            for said in CLOSES {
                line(said, text);
            }
        }
        Action::Fix | Action::PullRequest | Action::Merge => {}
        Action::Drop if is_cancelled(app, task) => {
            says.title = format!("Cancel task {task}?");
            line("It has never run, so there is nothing to remove.", text);
            line("", text);
            line(WHY, text);
        }
        Action::Drop => {
            says.title = format!("Drop task {task}?");
            line("The worktree is removed.", text);
            let kept = format!("The branch {} and the logs are kept.", branch(overview));
            line(&kept, text);
            line("Uncommitted changes are committed to the branch.", text);
            line("Ignored files, such as build output, are deleted.", dim);
            line("", text);
            line(WHY, text);
        }
    }
    says
}

/// The name of the branch, or nothing if the task is not known.
fn branch(overview: Option<&Task>) -> &str {
    overview.map_or("", |overview| &overview.branch)
}

/// What is wrong with a task, and what its agent gets to fix it.
fn fix(form: &Form, task: TaskId, theme: Theme, room: usize) -> Says {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let mut says = Says {
        title: format!("Fix task {task}?"),
        ..Says::default()
    };
    let plan = match &form.fix.plan.said {
        None => {
            let line = "Looking at what is wrong…".to_owned();
            says.before.push((line, dim));
            return says;
        }
        Some(Err(why)) => {
            let lines = wrap_words(why, room, MISSING_ROWS).into_iter();
            says.before
                .extend(lines.map(|line| (line, theme.bold(Hue::Red))));
            return says;
        }
        Some(Ok(plan)) => plan,
    };
    if let Some(number) = plan.pull_request {
        says.title = if form.is_about_closed() {
            format!("PR #{number} was closed. Do task {task} again?")
        } else {
            format!("Fix PR #{number}?")
        };
    }
    for report in &plan.faults {
        let fault = sentence(&one_line(&report.fault.to_string()));
        says.reasons
            .push((fit(&fault, room), theme.bold(Hue::Text)));
        // The field needs the room.
        for detail in report.details.iter().filter(|_| !form.fix.edits) {
            let detail = format!("  {}", one_line(detail));
            says.reasons.push((fit(&detail, room), dim));
        }
    }
    let mut after = |line: &str, style| says.after.push((fit(line, room), style));
    after("", text);
    if form.fix.edits {
        if form.fix.is_old {
            let line = "You wrote this before something else went wrong. It is not in it.";
            after(line, theme.bold(Hue::Yellow));
        }
        after("What the agent is told", text);
        return says;
    }
    let does = if form.is_about_closed() {
        "does the task again in another way"
    } else if plan.faults.len() > 1 {
        "fixes all of it in one run"
    } else {
        "fixes it"
    };
    let gets = evidence(plan);
    let told = if gets.is_empty() {
        format!("The agent {does}.")
    } else {
        format!("The agent gets {gets} and {does}.")
    };
    for line in wrap_words(&told, room, EVIDENCE_ROWS) {
        after(&line, text);
    }
    let then = if form.is_about_closed() {
        "Then all gates run. The result needs a new pull request."
    } else {
        "Then all gates run."
    };
    after(then, text);
    if plan.ignored_comments > 0 {
        let count = match plan.ignored_comments {
            1 => "1 comment is".to_owned(),
            count => format!("{count} comments are"),
        };
        let line = format!("{count} left out, from people outside the repository.");
        after(&line, theme.fg(Hue::Yellow));
    }
    says
}

/// What the agent gets about the faults of `plan`, as a list in words.
fn evidence(plan: &FixPlan) -> String {
    let mut all: Vec<String> = Vec::new();
    for report in &plan.faults {
        let has_details = !report.details.is_empty();
        let one = match &report.fault {
            Fault::GateNotPassed { name } | Fault::CheckFailed { name } if has_details => {
                format!("the log of {}", one_line(name))
            }
            Fault::Conflict { .. } => "the files in conflict".to_owned(),
            Fault::ChangesRequested { .. } | Fault::Closed if has_details => {
                "the comments".to_owned()
            }
            _ => continue,
        };
        if !all.contains(&one) {
            all.push(one);
        }
    }
    match all.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => all.concat(),
    }
}

/// What is pushed where, and what Nook writes into the pull request, or what is missing.
fn pull_request(app: &App, form: &Form, task: TaskId, theme: Theme, room: usize) -> Says {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let mut says = Says {
        title: format!("Open a pull request for task {task}?"),
        ..Says::default()
    };
    let plan = match &form.pull_request.plan.said {
        None => {
            says.before.push(("Asking GitHub…".to_owned(), dim));
            return says;
        }
        Some(Err(missing)) => {
            let lines = wrap(missing, room, MISSING_ROWS).into_iter();
            says.before
                .extend(lines.map(|line| (line, theme.bold(Hue::Red))));
            let rest = "Nothing was pushed. Everything else in Nook works without it.";
            says.before.push((fit(rest, room), dim));
            return says;
        }
        Some(Ok(plan)) => plan,
    };
    let target = &plan.target;
    let mut line = |line: &str, style: Style| says.before.push((fit(line, room), style));
    let commits = match plan.commits {
        0 => "which has every commit already".to_owned(),
        1 => "1 commit".to_owned(),
        count => format!("{count} commits"),
    };
    let repository = &target.repository;
    line(
        &format!("push      {} to {repository}, {commits}", plan.branch),
        text,
    );
    match target.pull_request {
        Some(number) => line(&format!("{INTO_NUMBER}{number} {}", plan.title), text),
        None => line(&format!("into      {}", target.base), text),
    }
    if plan.from_base > 0 {
        let (count, base) = (plan.from_base, &target.base);
        let more = format!("{count} of them are not from the task. They are on your {base} only.");
        line(&more, theme.bold(Hue::Yellow));
    }
    if let Some(early) = &target.early {
        line("", text);
        let whole = format!("It is too early: {}.", app.machine.commands_in(early));
        for row in wrap_words(&whole, room, MISSING_ROWS) {
            line(&row, theme.bold(Hue::Yellow));
        }
        says.title = format!("Open a pull request for task {task} all the same?");
    }
    let mut line = |line: &str, style: Style| says.before.push((fit(line, room), style));
    line("", text);
    if let Some(number) = target.pull_request {
        line("Nothing is forced, and nothing is merged.", dim);
        says.title = format!("Push task {task} to pull request #{number}?");
        return says;
    }
    line("Nook writes into it:", text);
    for line in plan.body.trim_end().lines() {
        let rows = wrap(line, room.saturating_sub(2), usize::MAX);
        if rows.is_empty() {
            says.reasons.push((String::new(), dim));
        }
        let rows = rows.into_iter().map(|row| (format!("  {row}"), dim));
        says.reasons.extend(rows);
    }
    says.after.push((String::new(), text));
    says.after.push(("Title".to_owned(), text));
    says
}

/// What is merged where, and what that means for the task, or why it cannot be merged.
fn merge(form: &Form, task: TaskId, theme: Theme, room: usize) -> Says {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let mut says = Says {
        title: format!("Merge the pull request of task {task}?"),
        ..Says::default()
    };
    let plan = match &form.merge.plan.said {
        None => {
            says.before.push(("Asking GitHub…".to_owned(), dim));
            return says;
        }
        Some(Err(why)) => {
            let lines = wrap_words(why, room, MISSING_ROWS).into_iter();
            says.before
                .extend(lines.map(|line| (line, theme.bold(Hue::Red))));
            says.before.push(("Nothing was merged.".to_owned(), dim));
            return says;
        }
        Some(Ok(plan)) => plan,
    };
    let target = &plan.target;
    says.title = format!("Merge pull request #{}?", target.number);
    let mut line = |line: &str, style: Style| says.before.push((fit(line, room), style));
    line(&one_line(&plan.title), theme.bold(Hue::Text));
    line("", text);
    let commit = target.commit.get(..12).unwrap_or(&target.commit);
    line(
        &format!("into    {} of {}", target.base, target.repository),
        text,
    );
    line(&format!("commit  {commit}"), text);
    line(&format!("checks  {}", plan.checks_said()), text);
    let reviews = one_line(&reviews_said(&plan.reviews));
    line(&format!("review  {reviews}"), text);
    if let [only] = plan.methods[..] {
        line(&format!("how     {}", method_name(only)), text);
    }
    line("", text);
    line("A merge cannot be undone.", theme.bold(Hue::Text));
    line(
        &format!("Nook then closes task {task}. It removes the worktree"),
        text,
    );
    line("and deletes the branch here. The logs are kept.", text);
    if plan.methods.len() > 1 {
        line("", text);
    }
    says
}

/// Where the issue goes and who can read it, or why there is none. The title and the
/// text are in their fields, as they are sent.
fn issue(app: &App, form: &Form, task: TaskId, theme: Theme, room: usize) -> Says {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let mut says = Says {
        title: format!("Open an issue from the note of task {task}?"),
        ..Says::default()
    };
    let draft = match &form.issue.draft.said {
        None => {
            says.before
                .push(("Drafting the issue from the note…".to_owned(), dim));
            return says;
        }
        Some(Err(why)) => {
            let lines = wrap_words(why, room, MISSING_ROWS).into_iter();
            says.before
                .extend(lines.map(|line| (line, theme.bold(Hue::Red))));
            let rest = "Nothing was sent to GitHub.";
            says.before.push((rest.to_owned(), dim));
            return says;
        }
        Some(Ok(draft)) => draft,
    };
    let repository = &draft.repository;
    says.before
        .push((fit(&format!("in        {repository}"), room), text));
    let public = format!("Anyone who can read {repository} can read it. Enter sends it.");
    let lines = wrap_words(&public, room, 2).into_iter();
    says.before.extend(lines.map(|line| (line, dim)));
    let sent = format!("{}\n{}", form.issue.title.text(), form.text.text());
    let paths = match app.home.as_deref() {
        Some(home) => nook_core::note_issue::home_paths(&sent, home),
        None => Vec::new(),
    };
    if let Some(first) = paths.first() {
        let more = match paths.len() {
            1 => String::new(),
            count => format!(" and {} more", count - 1),
        };
        let folder = app.machine.home_folder();
        let warning =
            format!("! It names a path in {folder}: {first}{more}. Change it if it is private.");
        let lines = wrap_words(&warning, room, 2).into_iter();
        says.before
            .extend(lines.map(|line| (line, theme.bold(Hue::Yellow))));
    }
    says.before.push((String::new(), text));
    let line = "The text, as it is sent. ↑ ↓ go through all of it.";
    says.after.push((fit(line, room), text));
    says
}

/// Every reason why the task needs the user, and how many of them they have not
/// looked at.
fn approval(app: &App, task: TaskId, theme: Theme, room: usize, says: &mut Says) {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let mut after = |line: &str, style| says.after.push((fit(line, room), style));
    match app.known(task) {
        Known::Reading => after("Reading the reasons…", dim),
        Known::Failed(failure) => {
            let line = format!("The reasons could not be read: {failure}");
            after(&line, theme.bold(Hue::Red));
        }
        Known::Results(results) => {
            let details = &results.details;
            let signals = &details.signals;
            let kinds: Vec<String> = signals.iter().map(kind_of).collect();
            let widest = kinds.iter().map(|kind| width(kind)).max().unwrap_or(0);
            let mut left = 0;
            for (signal, kind) in signals.iter().zip(&kinds) {
                let (mark, style) = if was_looked_at(details, signal, &app.spaces.shown().looked) {
                    ("○", dim)
                } else {
                    left += 1;
                    ("●", theme.fg(Hue::Yellow))
                };
                let gap = " ".repeat(widest - width(kind));
                let room_for_about = room.saturating_sub(widest + 4);
                let about = fit_about(signal, room_for_about)
                    .unwrap_or_else(|| fit_end(&signal.detail, room_for_about));
                let line = format!("{mark} {kind}{gap}  {about}");
                says.reasons.push((fit(&line, room), style));
            }
            let count = signals.len();
            if count > 1 {
                says.title = format!("Approve task {task} with all {count} reasons?");
            }
            match (count, left) {
                (0, _) => {}
                (_, 0) => after("You have looked at every reason.", text),
                _ => {
                    let line = format!("You have not looked at {left} of {count} (●).");
                    after(&line, theme.bold(Hue::Text));
                }
            }
            if signals
                .iter()
                .any(|signal| signal.kind == SignalKind::NoteLeft)
            {
                after("This says that you have read the note of the agent.", text);
            }
            let unfinished = unfinished(details);
            for gate in &unfinished {
                after(gate, theme.bold(Hue::Text));
            }
            if !unfinished.is_empty() {
                let more = "It was not checked to its end. <recheck> gives it more time.";
                after(&fill(app.settings.keys(), more), text);
            }
        }
    }
    after("Nothing is merged. Merging stays with you.", dim);
    after("", text);
    after("Note, if you want to keep one", text);
}
