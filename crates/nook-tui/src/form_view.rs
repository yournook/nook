use crate::action::Action;
use crate::app::App;
use crate::field::Field;
use crate::form::{Form, Known, Purpose, Row, drop, fix, merge};
use crate::input::Top;
use crate::issues::Way;
use crate::parts::{Button, columns, error_below_list, out_of_view};
use crate::resume_view;
use crate::text::width;
use crate::text::{fit, sentence, wrap};
use crate::theme::Hue;
use crate::ui::{Area as _, Does, Ui};
use crate::{issues_view, prompt_form, schedule_view};

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use std::ops::Range;

use nook_words::say;

pub(crate) mod says;

use says::says;

pub(crate) const WIDTH: u16 = 76;

pub(crate) const VALUE_AT: u16 = 8;

/// Where the text begins behind the word for it.
pub(crate) fn find_at() -> u16 {
    values_at(0, &[say!("Find")])
}

/// Where the values begin beside these `names`, but not before `least`.
pub(crate) fn values_at(least: u16, names: &[&str]) -> u16 {
    let widest = names.iter().map(|name| width(name)).max().unwrap_or(0);
    least.max(u16::try_from(widest + 1).unwrap_or(u16::MAX))
}

/// Like [`VALUE_AT`], for a dialog with a row for the priority, whose name is longer.
const VALUE_AT_LONG: u16 = 10;

/// How many rows an error has at least.
const ERROR_ROWS: usize = 3;

pub(crate) fn centered(screen: Rect, width: u16, height: u16) -> Rect {
    Rect {
        x: screen.x + (screen.width - width) / 2,
        y: screen.y + (screen.height - height) / 2,
        width,
        height,
    }
}

/// Returns where the cursor belongs, if the dialog has a field.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<(u16, u16)> {
    // Another window can cover what this one says.
    let is_on_top = app.top() == Top::Form;
    let mut form = app.form.take()?;
    let places = ui.hits.len();
    let cursor = if form.schedule.list.is_some() {
        schedule_view::draw(app, &mut form, ui, screen)
    } else if form.way == Way::Pick {
        issues_view::draw(app, &mut form, ui, screen)
    } else {
        draw_form(app, &mut form, ui, screen)
    };
    // Without room for a dialog, nothing was shown, and it has no places.
    let says_it = is_on_top
        && form.schedule.list.is_none()
        && form.way != Way::Pick
        && ui.hits.len() > places;
    form.said = app.said_in(&form).filter(|_| says_it);
    if form.said.is_some() {
        form.was_drawn();
    }
    form.release.was_drawn(says_it);
    let task = form.task().filter(|_| ui.hits.len() > places);
    if let Some(preview) = form.preview_mut() {
        preview.set_drawn(task.is_some());
    }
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
fn draw_form(app: &App, form: &mut Form, ui: &mut Ui<'_>, screen: Rect) -> Option<(u16, u16)> {
    let theme = ui.theme();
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
    let title = app.titled(&says.title, form.task());
    let (hue, _) = main_button(app, form);
    let mut rest = ui.form(screen, frame, (&title, hue)).inset();
    let buttons = rest.take_bottom(1);
    let below = rest.take_bottom(len(error.len()));
    let shown = usize::from(shown);
    form.scroll = form.scroll.min(says.reasons.len().saturating_sub(shown));
    let has_room = usize::from(rest.height).saturating_sub(says.before.len());
    form.release
        .show(form.scroll, shown.min(has_room), says.reasons.len());
    last_row(app, form, &mut ui, buttons);
    put_error(&mut ui, below, &error);

    let first = rest.row(0);
    put_rows(&mut ui, &mut rest, &says.before);
    let mut cursor = None;
    if form.purpose == Purpose::New {
        issues_view::tabs(&mut ui, first, form.way != Way::Write);
    }
    if form.rows().contains(&Row::Title) {
        cursor = named_row(app, form, &mut ui, rest.take_top(1), Row::Title);
        rest.take_top(1);
    }
    let visible = says.reasons.iter().skip(form.scroll).take(shown);
    put_rows(&mut ui, &mut rest, visible.chain(&says.after));
    if field_rows > 0 {
        let area = rest.take_top(field_rows);
        rest.take_top(1);
        ui.hits.push((area, Does::Row(Row::Text)));
        let at = field(&mut ui, area, &mut form.text, "");
        cursor = at.filter(|_| form.row == Some(Row::Text)).or(cursor);
    }
    if matches!(form.purpose, Purpose::Act(Action::Resume, _)) {
        resume_view::agent(form, &mut ui, rest);
    }
    // The title of an issue is above its text.
    let named = { form.rows().iter() }.filter(|row| !matches!(row, Row::Text | Row::Title));
    for &row in named {
        let at = named_row(app, form, &mut ui, rest.take_top(1), row);
        cursor = at.or(cursor);
    }
    ui.hint(frame, &out_of_view(form.scroll, shown, says.reasons.len()));
    cursor.filter(|_| !form.sending)
}

fn put_rows<'a>(
    ui: &mut Ui<'_>,
    rest: &mut Rect,
    lines: impl IntoIterator<Item = &'a (String, Style)>,
) {
    for (line, style) in lines {
        ui.put(rest.take_top(1), line, *style);
    }
}

pub(crate) struct Finder<'a> {
    pub(crate) ui: Ui<'a>,
    pub(crate) frame: Rect,
    pub(crate) rest: Rect,
    pub(crate) listed: u16,
    pub(crate) last: Rect,
}

/// The `error` is below the list, which gives it rows. Of the `height`, `other_rows` are not for
/// the list.
pub(crate) fn finder<'a>(
    ui: &'a mut Ui<'_>,
    screen: Rect,
    title: &str,
    (height, other_rows): (u16, u16),
    error: Option<&str>,
) -> Option<Finder<'a>> {
    let width = WIDTH.min(screen.width.saturating_sub(4));
    let height = height.min(screen.height);
    if width < 12 || height < 4 {
        return None;
    }
    let frame = centered(screen, width, height);
    let mut ui = ui.within(frame);
    let mut rest = ui.form(screen, frame, (title, Hue::Blue)).inset();
    let last = rest.take_bottom(1);
    let (error, listed) = error_below_list(error, width - 4, height.saturating_sub(other_rows));
    let error_rows = u16::try_from(error.len()).unwrap_or(0);
    put_error(&mut ui, rest.take_bottom(error_rows), &error);
    Some(Finder {
        ui,
        frame,
        rest,
        listed,
        last,
    })
}

/// Returns where the cursor belongs.
pub(crate) fn find_row(
    ui: &mut Ui<'_>,
    mut row: Rect,
    hue: Hue,
    find: &mut Field,
    hint: &str,
) -> Option<(u16, u16)> {
    ui.put(row, say!("Find"), ui.theme().fg(hue));
    row.take_left(find_at());
    field(ui, row, find, hint)
}

pub(crate) fn put_error(ui: &mut Ui<'_>, area: Rect, error: &[String]) {
    for (line, row) in error.iter().zip(area.rows()) {
        ui.put(row, line, ui.theme().bold(Hue::Red));
    }
}

/// How many rows there are to type in, if the screen has room for them.
fn field_rows(form: &Form, frame_width: u16) -> u16 {
    match form.purpose {
        Purpose::New => 7,
        Purpose::Act(Action::Resume | Action::Retry, _) if !form.rows().is_empty() => {
            resume_view::FIELD_ROWS
        }
        Purpose::Act(Action::Prompt, _) => resume_view::FIELD_ROWS,
        Purpose::Act(Action::Fix, _) if form.fix.edits => 7,
        Purpose::Act(Action::Reject, _) | Purpose::NoteLine(_) => 3,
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
            | Action::Resume
            | Action::Retry
            | Action::NoResume
            | Action::Update
            | Action::Recheck
            | Action::Merge
            | Action::HoldMerge
            | Action::LetNookMerge,
            _,
        )
        | Purpose::Issue(_) => 0,
    }
}

/// For the rows that have their value beside it.
fn name_of(row: Row) -> Option<&'static str> {
    Some(match row {
        Row::Title => say!("Title"),
        Row::Method => say!("How"),
        Row::Project => say!("Project"),
        Row::Agent => say!("Agent"),
        Row::Branch => say!("Branch"),
        Row::Scope => say!("Scope"),
        Row::Priority => say!("Priority"),
        Row::After => say!("After", as "a task"),
        Row::Text | Row::Find | Row::Talk | Row::Draft => return None,
    })
}

/// Returns where the cursor belongs, if it is in this row.
fn named_row(
    app: &App,
    form: &mut Form,
    ui: &mut Ui<'_>,
    mut area: Rect,
    row: Row,
) -> Option<(u16, u16)> {
    ui.hits.push((area, Does::Row(row)));
    let checked = |is_on, text| format!("[{}] {text}", if is_on { "x" } else { " " });
    let name = match row {
        Row::Text | Row::Find => return None,

        Row::Talk => &checked(
            form.talks,
            say!("Talk with the agent instead of letting it work alone"),
        ),
        Row::Draft => &checked(form.pull_request.draft, say!("Open it as a draft")),
        _ => name_of(row)?,
    };
    let has_the_keys = form.row == Some(row);
    let hue = if has_the_keys { Hue::Yellow } else { Hue::Text };
    ui.put(area, name, ui.theme().marked(hue, has_the_keys));
    let names: Vec<_> = form.rows().iter().copied().filter_map(name_of).collect();
    let least = if form.rows().contains(&Row::Priority) {
        VALUE_AT_LONG
    } else {
        VALUE_AT
    };
    area.take_left(values_at(least, &names));
    let at = match row {
        Row::Title => field(ui, area, &mut form.issue.title, ""),
        Row::Branch => {
            let name = match form.suggested.as_str() {
                "" => "nook/<id>",
                name => name,
            };
            let hint = say!("{name}, unless you name one", name);
            field(ui, area, &mut form.branch, &hint)
        }
        Row::Scope => {
            let hint = say!("Any file, or patterns: src/** docs/*.md");
            field(ui, area, &mut form.scope, hint)
        }
        Row::Project => {
            app.draw_projects(ui, area);
            None
        }
        Row::Method => {
            merge::methods(form, ui, area);
            None
        }
        Row::Priority => {
            schedule_view::priorities(form, ui, area);
            None
        }
        Row::After => {
            schedule_view::earlier(app, form, ui, area);
            None
        }
        Row::Agent => {
            agents(app, form, ui, area);
            None
        }
        Row::Text | Row::Find | Row::Talk | Row::Draft => None,
    };
    at.filter(|_| has_the_keys)
}

/// The `hint` says what other keys do.
pub(crate) fn foot(ui: &mut Ui<'_>, mut row: Rect, all: &[Button], hint: &str) {
    let used = ui.buttons(row, all);
    row.take_left(used + 1);
    ui.put(row, hint, ui.theme().fg(Hue::Dim));
}

fn last_row(app: &App, form: &Form, ui: &mut Ui<'_>, last: Rect) {
    let (hue, verb) = main_button(app, form);
    if form.sending {
        let waits = match form.purpose {
            Purpose::Act(Action::Stop, _) => say!("Waiting until it has ended…"),
            Purpose::Act(Action::PullRequest, _) => say!("Pushing…"),
            Purpose::Act(Action::Merge, _) => say!("Merging…"),
            Purpose::Act(Action::Close, _) => say!("Closing…"),
            Purpose::Issue(_) => say!("Opening the issue…"),
            _ => say!("Asking the daemon…"),
        };
        ui.put(last, waits, ui.theme().bold(hue));
        return;
    }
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
        all.extend(fix::buttons(app, form));
    }
    if !app.given_up(form).is_empty() {
        all.push(Button::new(KeyCode::Char('x'), "x", say!("Do not wait")));
        all.push(Button::new(KeyCode::Char('D'), "D", say!("Drop this too")));
    }
    let leave = if all.is_empty() {
        say!("Close")
    } else {
        say!("Cancel")
    };
    all.push(Button::new(KeyCode::Esc, "esc", leave));
    foot(ui, last, &all, &hint(app, form));
}

fn main_button(app: &App, form: &Form) -> (Hue, String) {
    let (hue, verb) = match form.purpose {
        Purpose::New => (Hue::Blue, say!("Start")),
        Purpose::Act(action, task) => {
            let verb = match action {
                Action::Fix | Action::Resume | Action::Merge if form.lacks_something() => {
                    say!("Try again")
                }
                Action::Close => say!("Close it"),
                Action::Prompt => prompt_form::main_verb(form),
                Action::NoResume => say!("Do not resume"),
                Action::Fix if form.is_about_closed() => say!("Do it again"),
                Action::PullRequest => match &form.pull_request.plan.said {
                    Some(Err(_)) => say!("Try again"),
                    Some(Ok(plan)) if plan.target.pull_request.is_some() => say!("Push"),
                    _ => say!("Push and open"),
                },
                Action::Drop if drop::is_cancelled(app, task) => say!("Cancel it"),
                Action::LetNookMerge if !form.release.is_read() => say!("Read on"),
                other => other.label(),
            };
            (action.hue(), verb)
        }
        Purpose::Issue(_) if form.lacks_something() => (Hue::Green, say!("Try again")),
        Purpose::Issue(_) => (Hue::Green, say!("Open issue")),
        Purpose::NoteLine(_) => (Hue::Yellow, say!("Keep it")),
    };
    (hue, verb.to_owned())
}

fn hint(app: &App, form: &Form) -> String {
    let next = if form.rows().len() > 1 {
        format!("tab {}", say!("Next"))
    } else {
        String::new()
    };
    match form.row {
        Some(Row::Agent) => format!("← → {}  {next}", say!("Another agent")),
        Some(Row::Project) => format!("← → {}  {next}", say!("Another project")),
        Some(Row::Method) => format!("← → {}", say!("Another way")),
        Some(Row::Priority) => format!("← → {}  {next}", say!("Another one")),
        Some(Row::After) => format!("space {}  {next}", say!("Lists the tasks")),
        Some(Row::Talk | Row::Draft) => format!("space {}  {next}", say!("Changes it")),
        Some(Row::Text) if !form.purpose.has_one_line() => {
            format!("{} {}  {next}", app.keyboard.new_line(), say!("New line"))
        }
        _ => next,
    }
}

/// The `hint` is in it while it is empty.
pub(crate) fn field(
    ui: &mut Ui<'_>,
    area: Rect,
    field: &mut Field,
    hint: &str,
) -> Option<(u16, u16)> {
    ui.fill(area, Hue::Surface);
    let (inner, theme) = (area.inset(), ui.theme());
    if field.text().is_empty() {
        ui.put(inner, hint, theme.fg(Hue::Dim));
    }
    field.draw(&mut ui.canvas, inner, &theme)
}

fn agents(app: &App, form: &Form, ui: &mut Ui<'_>, area: Rect) {
    let theme = ui.theme();
    let names = match &form.agents {
        Some(Ok(names)) => names,
        Some(Err(error)) => {
            ui.put(area, &sentence(error), theme.fg(Hue::Red));
            return;
        }
        None => {
            ui.put(area, say!("Reading nook.toml…"), theme.fg(Hue::Dim));
            return;
        }
    };
    let last = app.last_agent(form);
    let marked = form.agent(last.as_deref());
    let at = names.iter().position(|name| Some(name.as_str()) == marked);
    chips(ui, area, names, at, |index| {
        Does::Agent(names[index].clone())
    });
}

/// The marked name, which is at `at`, is always in view. `does` is what a click on a name does. At
/// an end where names are left out, a mark says how many, and a click on it chooses the next one
/// there.
pub(crate) fn chips(
    ui: &mut Ui<'_>,
    mut area: Rect,
    names: &[impl AsRef<str>],
    at: Option<usize>,
    does: impl Fn(usize) -> Does,
) {
    let theme = ui.theme();
    let widest = usize::from(area.width.saturating_sub(2));
    let chips: Vec<String> = names
        .iter()
        .map(|name| format!(" {} ", fit(name.as_ref(), widest)))
        .collect();
    let widths: Vec<u16> = chips.iter().map(|chip| columns(chip)).collect();
    let marked = at.unwrap_or(0);
    let Range { start: first, end } = in_view(&widths, marked, area.width);
    let mark = |ui: &mut Ui<'_>, place: Rect, text: &str, index: usize| {
        ui.put(place, text, ui.theme().fg(Hue::Dim));
        ui.hits.push((place, does(index)));
    };
    if first > 0 {
        let text = format!("+{first}");
        // It goes, not the marked name, if there is no room for both.
        if columns(&text) + 1 + widths[marked] <= area.width {
            mark(ui, area.take_left(columns(&text)), &text, first - 1);
            area.take_left(1);
        }
    }
    for (index, chip) in chips.iter().enumerate().take(end).skip(first) {
        if widths[index] > area.width {
            break;
        }
        let place = area.take_left(widths[index]);
        area.take_left(1);
        let style = if Some(index) == at {
            theme.filled(Hue::Blue).add_modifier(Modifier::BOLD)
        } else if ui.look.is_over(place) {
            theme.ground(Hue::Hover).add_modifier(Modifier::BOLD)
        } else {
            theme.ground(Hue::Surface)
        };
        ui.canvas.fill(place, style);
        ui.put(place, chip, style);
        ui.hits.push((place, does(index)));
    }
    if end < chips.len() {
        let text = format!("+{}", chips.len() - end);
        if columns(&text) <= area.width {
            mark(ui, area.take_right(columns(&text)), &text, end);
        }
    }
}

/// The names that a row of `width` columns shows, with room for the marks of those that it leaves
/// out. The one at `marked` is among them.
fn in_view(widths: &[u16], marked: usize, width: u16) -> Range<usize> {
    let fits = |first: usize, end: usize| {
        // `+N` and the empty column between it and the names.
        let mark = |left_out: usize| match left_out {
            0 => 0,
            _ => format!("+{left_out}").len() + 1,
        };
        let names = widths[first..end].iter().map(|&it| usize::from(it) + 1);
        mark(first) + names.sum::<usize>() - 1 + mark(widths.len() - end) <= usize::from(width)
    };
    let past_marked = widths.len().min(marked + 1);
    let first = (0..marked).find(|&first| fits(first, past_marked));
    let first = first.unwrap_or(marked);
    let mut ends = (past_marked..=widths.len()).rev();
    let end = ends.find(|&end| end > first && fits(first, end));
    first..end.unwrap_or(past_marked)
}

#[cfg(test)]
mod tests;
