//! Drawing the details of a task, as a dialog over the board.

use std::time::SystemTime;

use nook_core::event::{Signal, Subject};
use nook_core::pull_request::{PullRequestState, PullRequestUnreachable};
use nook_core::subscription::TaskOverview;
use nook_core::task::TaskId;
use nook_core::task::TaskState;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use unicode_segmentation::UnicodeSegmentation;

use crate::action::Action;
use crate::app::{App, Bottom, Group, Layout, Link};
use crate::canvas::{Canvas, THICK, THIN};
use crate::card::{Standing, age, steps, title, waits_on_pull_request};
use crate::details::{Details, Item, Looked, Pane, Status, TextState, Tone, fit_about};
use crate::doc::{LineKind, Pager, Row as TextRow};
use crate::motion::{Mark, Motion};
use crate::number::{NumberHits, Numbered, link, link_in_reason, link_in_title, link_lines};
use crate::parts::{
    Button, ButtonHits, Look, buttons, buttons_at_the_right, columns, edge_hint, foot,
    help_and_cross, row_ground, titled,
};
use crate::select::{Place, Selection, Span, Spot};
use crate::talk;
use crate::text::{fit, fit_end, width, wrap, wrap_between_words};
use crate::theme::{Hue, Theme};

/// How wide the list is beside the text.
const LIST_WIDTH: u16 = 46;

/// How tall the list is above the text.
const LIST_HEIGHT: u16 = 9;

/// The rows inside the frame from which the actions have a row of their own.
const ROWS_FOR_ACTIONS: u16 = 26;

/// Where the parts of the dialog were drawn the last time, for the mouse.
#[derive(Debug, Default)]
pub(crate) struct DialogHits {
    pub(crate) frame: Rect,
    pub(crate) cross: Rect,
    pub(crate) list: Rect,
    pub(crate) text: Rect,
    /// The rows of what is said above the text, and what is said.
    pub(crate) note: Option<(Rect, String)>,
    /// The rows of the text itself, if there is one.
    pub(crate) body: Option<Rect>,
    /// The rows of the items, with the place of the item among all of them.
    pub(crate) items: Vec<(Rect, usize)>,
}

impl DialogHits {
    pub(crate) fn item(&self, position: Position) -> Option<usize> {
        let mut items = self.items.iter();
        items
            .find(|(area, _)| area.contains(position))
            .map(|&(_, at)| at)
    }
}

/// Where the task is among those that need the user, or its mark.
fn place_of(task: TaskId, mark: Mark, waiting: &[TaskId], motion: Motion) -> String {
    match waiting.iter().position(|&id| id == task) {
        Some(at) => format!("{} of {}", at + 1, waiting.len()),
        None => motion.symbol(mark).to_owned(),
    }
}

/// Draws the details of `app` over the faded `screen`. Returns the last row in the
/// frame, with an empty one above it for a message. Draws nothing if there is no
/// room or no details are open.
pub(crate) fn draw(
    app: &mut App,
    now: SystemTime,
    canvas: &mut Canvas<'_>,
    screen: Rect,
) -> Option<Rect> {
    let look = app.look();
    let theme = look.theme;
    let board = app.spaces.shown().board();
    let narrow = app.layout == Layout::List;
    let has_page = app.page().is_some();
    let details = app.details.as_mut()?;
    let overview = app.spaces.shown().live.task(details.task)?;
    let frame = frame_in(screen, narrow, &app.spaces.shown().link);
    if frame.width < 4 || frame.height < 4 {
        return None;
    }
    let mut hits = DialogHits {
        frame,
        ..DialogHits::default()
    };
    canvas.fill(frame, theme.ground(Hue::Ground));
    let mut canvas = canvas.within(frame);
    let Standing { mark, hue, .. } = Standing::of(overview);
    canvas.frame(frame, &THICK, theme.edge(hue));

    let waiting = board.column(Group::NeedsYou);
    let place = place_of(overview.task.id, mark, waiting, look.motion);
    let about = (&*place, hue, None);
    let (button_hits, numbers) = (&mut app.hits.buttons, &mut app.hits.numbers);
    hits.cross = top_line(&mut canvas, frame, overview, about, now, look, button_hits);

    let inner = Rect {
        x: frame.x + 1,
        y: frame.y + 1,
        width: frame.width - 2,
        height: frame.height - 2,
    };
    let mut canvas = canvas.within(inner);
    let row = |y| Rect {
        y,
        height: 1,
        ..inner
    };
    let status = Status::of(overview, details, &app.spaces.shown().looked, now);
    steps_line(&mut canvas, row(inner.y), overview, &status.next, look);
    let others_wait = waiting.iter().any(|&id| id != overview.task.id);
    let next: &[Button] = if others_wait && overview.task.state != TaskState::NeedsReview {
        &[Button::new(KeyCode::Tab, "tab", "next task")]
    } else {
        &[]
    };
    let status_row = row(inner.y + 1);
    let next = (hue, next);
    let more = status_line(&mut canvas, status_row, &status, next, look, button_hits);
    link_in_reason(&mut canvas, look, more.at(), overview, numbers);

    // The last row, the one above it for a message, and above that the actions.
    let foot_row = row(inner.bottom() - 1);
    let has_room = inner.height >= ROWS_FOR_ACTIONS;
    let is_small = |action| matches!(action, Action::Recheck | Action::Close | Action::Drop);
    let (large, small): (Vec<Action>, Vec<Action>) = Action::offered(overview)
        .into_iter()
        .partition(|&action| has_room && !is_small(action));
    let talk = talk::button(overview);
    let talks_large = talk.is_some() && has_room;
    // What the user is to look at on GitHub is a button of its own.
    let page_large = has_page && waits_on_pull_request(overview) && has_room;
    let merge_waits = Action::merge_that_waits(overview, !has_room);
    let waits_large = merge_waits.is_some() && has_room;
    let has_large = talks_large || page_large || waits_large || !large.is_empty();
    let body = Rect {
        y: inner.y + 2,
        height: inner.height.saturating_sub(4 + u16::from(has_large)),
        ..inner
    };
    let (list, text) = areas(body, narrow);
    (hits.list, hits.text) = (list, text);
    draw_list(
        &mut canvas,
        list,
        details,
        &app.spaces.shown().looked,
        hue,
        look,
        (&mut hits, &mut *numbers),
    );
    let with = (now, look, app.selection.as_mut());
    draw_text(&mut canvas, text, details, with, (&mut hits, numbers));
    if inner.height > 2 && !matches!(app.bottom, Bottom::Find(_) | Bottom::Command(_)) {
        let area = Rect {
            y: foot_row.y.saturating_sub(2),
            ..foot_row
        };
        let reasons = details.signals(&app.spaces.shown().looked).0;
        let large = LargeButtons {
            actions: &large,
            reasons,
            talks: talks_large.then(|| talk::is_open(overview)),
            has_pull_request: overview.pull_request.is_some() && pull_request_is_open(overview),
            has_page: page_large,
            merge_waits: merge_waits.clone().filter(|_| has_room),
        };
        large_buttons(&mut canvas, look, area, large, button_hits);
        let talk = talk.filter(|_| !talks_large);
        let small = small_buttons(&small, talk, merge_waits.filter(|_| !has_room));
        let (all, moves) = keys_of(details, small, others_wait, has_page && !page_large);
        foot(&mut canvas, look, foot_row, &all, moves, button_hits);
    }
    app.hits.dialog = Some(hits);
    Some(foot_row)
}

/// The buttons of `actions` and of the conversation for the last row. The one for a merge
/// that is not possible now is where that of a possible one would be.
fn small_buttons(
    actions: &[Action],
    talk: Option<Button>,
    merge_waits: Option<Button>,
) -> Vec<Button> {
    let ends = |action: &&Action| matches!(action, Action::Close | Action::Drop);
    let mut all = talk::buttons_with(talk, actions);
    let at = all.len() - actions.iter().filter(ends).count();
    all.splice(at..at, merge_waits);
    all
}

/// Whether the pull request that Nook opened for the task is still open, or no
/// answer of GitHub says it is not. A push goes to an open one only.
fn pull_request_is_open(overview: &TaskOverview) -> bool {
    let status = overview.pull_request_status.as_ref();
    status.is_none_or(|status| status.state == PullRequestState::Open)
}

/// Where the details are.
pub(crate) fn frame_in(screen: Rect, narrow: bool, link: &Link) -> Rect {
    // The notice under the head stays in view.
    let notice = !matches!(link, Link::Connecting | Link::Live);
    let (left, top, bottom) = if narrow {
        (1, 1 + u16::from(notice), 1)
    } else {
        (4, 2, 2)
    };
    Rect {
        x: screen.x + left,
        y: screen.y + top,
        width: screen.width.saturating_sub(2 * left),
        height: screen.height.saturating_sub(top + bottom),
    }
}

/// Where the list and the text are.
fn areas(body: Rect, narrow: bool) -> (Rect, Rect) {
    if narrow {
        let height = LIST_HEIGHT.min(body.height / 2 + 1).min(body.height);
        let text = Rect {
            y: body.y + height,
            height: body.height - height,
            ..body
        };
        (Rect { height, ..body }, text)
    } else {
        let width = LIST_WIDTH.min(body.width / 2);
        let text = Rect {
            x: body.x + width + 1,
            width: body.width.saturating_sub(width + 1),
            ..body
        };
        (Rect { width, ..body }, text)
    }
}

/// The filled buttons of the details.
struct LargeButtons<'a> {
    actions: &'a [Action],
    /// How many the task has for the user.
    reasons: usize,
    /// Whether the user talks with the agent already, if they can. That comes before
    /// the actions, and a new conversation after them.
    talks: Option<bool>,
    /// Whether Nook opened one.
    has_pull_request: bool,
    /// Whether the page of the task on GitHub has a button.
    has_page: bool,
    /// The button for a merge that is not possible now, which is after the actions.
    merge_waits: Option<Button>,
}

/// Draws the filled buttons in `row`.
fn large_buttons(
    canvas: &mut Canvas<'_>,
    look: Look,
    row: Rect,
    LargeButtons {
        actions,
        reasons,
        talks,
        has_pull_request,
        has_page,
        merge_waits,
    }: LargeButtons<'_>,
    hits: &mut ButtonHits,
) {
    let name = |action| match action {
        Action::PullRequest if has_pull_request => "Push to the pull request".to_owned(),
        Action::PullRequest => "Open a pull request".to_owned(),
        Action::Approve if reasons > 1 => format!("Approve all {reasons}"),
        Action::Approve => "Approve".to_owned(),
        Action::Reject => "Reject".to_owned(),
        Action::Stop => "Stop".to_owned(),
        Action::Fix => "Fix".to_owned(),
        Action::Retry => "Run again".to_owned(),
        Action::Recheck => "Check again".to_owned(),
        Action::Merge => "Merge".to_owned(),
        Action::Close => "Close the pull request".to_owned(),
        Action::Drop => "Drop".to_owned(),
    };
    let button = |&action: &Action| {
        let key = KeyCode::Char(action.key());
        Button::new(key, action.label(), name(action)).filled(action.hue())
    };
    let mut all: Vec<Button> = actions.iter().map(button).chain(merge_waits).collect();
    if let Some(goes_on) = talks {
        let (at, name) = if goes_on {
            (0, "Go on talking")
        } else {
            (all.len(), "Talk to the agent")
        };
        let talk = Button::new(KeyCode::Char('i'), "i", name).filled(Hue::Mauve);
        all.insert(at, talk);
    }
    if has_page {
        all.push(Button::new(KeyCode::Char('O'), "O", "Open on GitHub").filled(Hue::Blue));
    }
    let inner = Rect {
        x: row.x + 1,
        width: row.width.saturating_sub(2),
        ..row
    };
    buttons(canvas, look, inner, &all, hits);
}

/// What can be done in the details, and the keys that only move.
fn keys_of(
    details: &Details,
    actions: Vec<Button>,
    others_wait: bool,
    has_page: bool,
) -> (Vec<Button>, &'static str) {
    let (close, moves) = match details.pane {
        Pane::List => ("close", "j k move  ctrl+d ctrl+u scroll  / find"),
        Pane::Text => ("back", "j k scroll  g G first, last  / find"),
    };
    let mut all = vec![
        Button::new(KeyCode::Char(' '), "space", "keys"),
        Button::new(KeyCode::Char('q'), "q", close),
    ];
    if details.search.is_some() {
        all.push(Button::new(KeyCode::Char('n'), "n", "next match"));
    }
    all.extend(actions);
    if others_wait {
        all.push(Button::new(KeyCode::Tab, "tab", "next"));
    }
    if details.has_other_stream() {
        let other = if details.shows_stderr() {
            "stdout"
        } else {
            "stderr"
        };
        all.push(Button::new(KeyCode::Char('e'), "e", other));
    }
    if has_page {
        all.push(Button::new(KeyCode::Char('O'), "O", "GitHub"));
    }
    (all, moves)
}

/// The title, the number, the run if it is given, and the age of the task, the button
/// of the help, and the cross. Returns where the cross is.
pub(crate) fn top_line(
    canvas: &mut Canvas<'_>,
    frame: Rect,
    overview: &TaskOverview,
    (place, hue, run): (&str, Hue, Option<u32>),
    now: SystemTime,
    look: Look,
    hits: &mut ButtonHits,
) -> Rect {
    let theme = look.theme;
    let y = frame.y;
    let cross = help_and_cross(canvas, look, frame, hits);
    let age = age(overview.state_since, now);
    let run = run.map_or(String::new(), |run| format!("run {run} · "));
    let right = format!(" task {} · {run}{age} ", overview.task.id);
    let whole = usize::from(frame.width);
    let room = whole.saturating_sub(width(&right) + 16);
    let room = if room >= 10 {
        let at = cross.x - 5 - columns(&right);
        canvas.put(at, y, &right, theme.fg(Hue::Dim));
        room
    } else {
        whole.saturating_sub(13)
    };
    if room > 0 {
        let heading = fit(&format!("{place}  {}", title(overview)), room);
        let style = theme.bold(hue);
        canvas.put(frame.x + 2, y, &format!(" {heading} "), style);
    }
    cross
}

/// The steps of the task, and what comes next.
pub(crate) fn steps_line(
    canvas: &mut Canvas<'_>,
    row: Rect,
    overview: &TaskOverview,
    next: &str,
    look: Look,
) {
    let theme = look.theme;
    let mut x = row.x + 1;
    for (at, (step, style)) in steps(overview, look, " ").iter().enumerate() {
        if at > 0 {
            x += canvas.put(x, row.y, " ─ ", theme.fg(Hue::Line));
        }
        x += canvas.put(x, row.y, step, *style);
    }
    let next = fit(next, usize::from(row.width).saturating_sub(1));
    let at = row.right().saturating_sub(1 + columns(&next));
    if at >= x + 2 {
        canvas.put(at, row.y, &next, theme.fg(Hue::Dim));
    }
}

/// What was drawn from a place on.
pub(crate) struct Drawn {
    x: u16,
    y: u16,
    text: String,
}

impl Drawn {
    pub(crate) fn at(&self) -> (u16, u16, &str) {
        (self.x, self.y, &self.text)
    }
}

/// Draws where a task stands. Returns what is said after the name of that.
pub(crate) fn status_line(
    canvas: &mut Canvas<'_>,
    row: Rect,
    status: &Status,
    (hue, buttons): (Hue, &[Button]),
    look: Look,
    hits: &mut ButtonHits,
) -> Drawn {
    let theme = look.theme;
    canvas.fill(row, theme.ground(Hue::Panel));
    let name = format!("{} {}", look.motion.symbol(status.mark), status.name);
    let inner = Rect {
        x: row.x + 1,
        width: row.width.saturating_sub(1),
        ..row
    };
    // Where the task stands is more important than the buttons.
    let wanted = columns(&name) + 2 + columns(&status.more).min(20);
    let side = Rect {
        x: inner.x + wanted.min(inner.width),
        width: inner.width.saturating_sub(wanted),
        ..row
    };
    let left = buttons_at_the_right(canvas, look, side, buttons, hits);
    let room = usize::from((wanted + left).min(inner.width).saturating_sub(1));
    let used = canvas.put(inner.x, row.y, &fit(&name, room), theme.bold(hue));
    let text = fit(&status.more, room.saturating_sub(usize::from(used) + 2));
    let (x, y) = (inner.x + used + 2, row.y);
    canvas.put(x, y, &text, theme.fg(Hue::Text));
    Drawn { x, y, text }
}

/// The border of a part, which has a color while the part has the keys.
pub(crate) fn pane_border(theme: Theme, has_the_keys: bool, hue: Hue) -> Style {
    if has_the_keys {
        theme.edge(hue)
    } else {
        theme.fg(Hue::Line)
    }
}

/// A row of the list.
enum Row<'a> {
    Heading(&'a str, Tone),
    /// The first line of the item at this place.
    Item(usize, &'a Item),
    /// What the item is about.
    About(usize, String),
}

fn draw_list(
    canvas: &mut Canvas<'_>,
    area: Rect,
    details: &mut Details,
    looked: &Looked,
    hue: Hue,
    look: Look,
    (hits, numbers): (&mut DialogHits, &mut NumberHits),
) {
    let theme = look.theme;
    let border = pane_border(theme, details.pane == Pane::List, hue);
    titled(canvas, area, &THIN, border, ("task", theme.bold(hue)));
    let height = usize::from(area.height).saturating_sub(2);
    let room = usize::from(area.width).saturating_sub(4);
    if height == 0 || room < 4 {
        return;
    }
    let chosen = details.at();
    let mut rows = Vec::new();
    let mut at = 0;
    for section in &details.sections {
        rows.push(Row::Heading(&section.title, section.tone));
        for item in &section.items {
            rows.push(Row::Item(at, item));
            let about = item.about.as_deref().map(|about| {
                let fitted = item.signal().and_then(|signal| fit_about(signal, room - 2));
                Row::About(at, fitted.unwrap_or_else(|| fit_end(about, room - 2)))
            });
            rows.extend(about);
            at += 1;
        }
    }
    let is_chosen = |row: &Row<'_>| match row {
        Row::Heading(..) => false,
        Row::Item(at, _) | Row::About(at, _) => Some(*at) == chosen,
    };
    let mut first = details.scroll.min(rows.len().saturating_sub(height));
    if let (Some(from), Some(to)) = (
        rows.iter().position(is_chosen),
        rows.iter().rposition(is_chosen),
    ) {
        // The heading goes with the first item under it.
        let from = match rows.get(from.wrapping_sub(1)) {
            Some(Row::Heading(..)) => from - 1,
            _ => from,
        };
        first = first.max((to + 1).saturating_sub(height)).min(from);
    }

    let x = area.x + 2;
    for (row, y) in rows.iter().skip(first).take(height).zip(area.y + 1..) {
        let row_area = Rect {
            x: area.x + 1,
            y,
            width: area.width - 2,
            height: 1,
        };
        match row {
            Row::Heading(title, tone) => {
                canvas.put(x, y, &fit(title, room), theme.bold(tone.hue()));
                continue;
            }
            Row::Item(at, _) | Row::About(at, _) => hits.items.push((row_area, *at)),
        }
        row_ground(canvas, look, row_area, is_chosen(row));
        match row {
            Row::Heading(..) => {}
            Row::About(_, about) => {
                let style = theme.fg(Hue::Text);
                canvas.put(x + 2, y, about, style);
            }
            Row::Item(_, item) => {
                let pointer = match item.signal() {
                    _ if is_chosen(row) && item.signal().is_some() => ("▸", Hue::Yellow),
                    _ if is_chosen(row) => ("▸", Hue::Blue),
                    Some(signal) if details.was_looked_at(signal, looked) => ("○", Hue::Dim),
                    Some(_) => ("●", Hue::Yellow),
                    None => (" ", Hue::Dim),
                };
                canvas.put(x, y, pointer.0, theme.fg(pointer.1));
                let place = (x + 2, y, room - 2);
                item_line(canvas, place, item, is_chosen(row), look, numbers);
            }
        }
    }
    let below = rows.len().saturating_sub(first + height);
    let hint = match (first, below) {
        (0, 0) => String::new(),
        (above, 0) => format!("↑ {above} more"),
        (0, below) => format!("↓ {below} more"),
        (above, below) => format!("↑ {above}  ↓ {below} more"),
    };
    edge_hint(canvas, area, &hint, theme);
    if rows.is_empty() {
        let text = details.reading.failure.as_ref().map_or_else(
            || "Reading the results…".to_owned(),
            |failure| format!("Could not read the results: {failure}"),
        );
        for (line, y) in wrap(&text, room, height).iter().zip(area.y + 1..) {
            canvas.put(x, y, line, theme.fg(Hue::Dim));
        }
    }
    details.scroll = first;
}

/// The line of an item from (`x`, `y`) on, with `room` columns.
fn item_line(
    canvas: &mut Canvas<'_>,
    (mut x, y, mut room): (u16, u16, usize),
    item: &Item,
    chosen: bool,
    look: Look,
    numbers: &mut NumberHits,
) {
    let (theme, motion) = (look.theme, look.motion);
    let mut style = match item.signal() {
        Some(_) => theme.bold(Hue::Yellow),
        None if chosen => theme.bold(Hue::Text),
        None if item.is_dim => theme.fg(Hue::Dim),
        None => theme.fg(Hue::Text),
    };
    if let Some((mark, tone)) = item.mark {
        canvas.put(x, y, motion.symbol(mark), theme.bold(tone.hue()));
        if tone == Tone::Bad {
            style = style.patch(theme.fg(Hue::Red));
        }
        (x, room) = (x + 2, room.saturating_sub(2));
    }
    let dim = theme.fg(Hue::Dim);
    let time = item.runs_since.map(|since| motion.running_for(since));
    let right = fit(time.as_deref().unwrap_or(&item.right), room / 3);
    let used = width(&right);
    let end = x + u16::try_from(room - used).unwrap_or(0);
    canvas.put(end, y, &right, dim);
    // The text of a note is from the agent, so a number in it is no link.
    let (beside, in_text) = match item.number.as_ref() {
        Some(number @ Numbered::FromNote(..)) => (Some(number), None),
        number => (None, number),
    };
    if let Some(number) = beside {
        link(canvas, look, (end, y, &right), number, numbers);
    }
    let room = room.saturating_sub(used + usize::from(used > 0) * 2);
    let text = if item.is_path() {
        fit_end(&item.text, room)
    } else {
        fit(&item.text, room)
    };
    let used = canvas.put(x, y, &text, style);
    if let Some(number) = in_text {
        link(canvas, look, (x, y, &text), number, numbers);
    }
    // What a note says is on the next line.
    let is_note = |signal: &&Signal| matches!(signal.subject, Some(Subject::Note { .. }));
    if let Some(signal) = item.signal().filter(|signal| !is_note(signal)) {
        let room = room.saturating_sub(usize::from(used) + 2);
        canvas.put(x + used + 2, y, &fit(&signal.detail, room), dim);
    }
}

/// The style of a line, and its background if it has one.
fn line_style(theme: Theme, kind: LineKind) -> (Style, Option<Hue>) {
    match kind {
        LineKind::Plain | LineKind::Issue => (theme.fg(Hue::Text), None),
        LineKind::Added => (theme.fg(Hue::Green), Some(Hue::Added)),
        LineKind::Removed => (theme.fg(Hue::Red), Some(Hue::Removed)),
        LineKind::Hunk => (theme.fg(Hue::Cyan), None),
        LineKind::File => (theme.bold(Hue::Blue), None),
        LineKind::Failure => (theme.fg(Hue::Red), None),
        LineKind::Waits => (theme.fg(Hue::Yellow), None),
        LineKind::Author => (theme.fg(Hue::Mauve), None),
        LineKind::Quiet => (theme.fg(Hue::Dim), None),
    }
}

/// Why what is said about a pull request is old.
pub(crate) fn silence(unreachable: &PullRequestUnreachable, now: SystemTime) -> String {
    let since = age(unreachable.last_answer, now);
    format!(
        "GitHub does not answer since {since}: {}",
        unreachable.detail
    )
}

fn draw_text(
    canvas: &mut Canvas<'_>,
    area: Rect,
    details: &mut Details,
    (now, look, mut selection): (SystemTime, Look, Option<&mut Selection>),
    (hits, numbers): (&mut DialogHits, &mut NumberHits),
) {
    let theme = look.theme;
    let border = pane_border(theme, details.pane == Pane::Text, Hue::Blue);
    let Some(item) = details.current() else {
        canvas.frame(area, &THIN, border);
        return;
    };
    let stderr = details.shows_stderr();
    let stream = match (item.is_log(), stderr) {
        (false, _) => "",
        (true, false) => ", standard output",
        (true, true) => ", standard error",
    };
    let title = format!("{}{stream}", item.title);
    titled(canvas, area, &THIN, border, (&title, theme.bold(Hue::Blue)));
    if let Some(number) = &item.number {
        link_in_title(canvas, look, (area, &title), number, numbers);
    }
    let height = usize::from(area.height).saturating_sub(2);
    let room = usize::from(area.width).saturating_sub(4);
    if height == 0 || room == 0 {
        return;
    }
    let (x, mut y) = (area.x + 2, area.y + 1);
    let silent = item.unreachable.as_ref();
    let silent = silent.map(|unreachable| silence(unreachable, now));
    let note = item.note.clone().or(silent).unwrap_or_default();
    let note_area = Rect {
        x,
        y,
        width: area.width - 4,
        height: area.height / 2,
    };
    let rows = wrap_between_words(&note, room, height / 2);
    let still = still_in(&mut selection, Place::Note);
    let note_area = draw_note(canvas, note_area, &rows, still, theme);
    if let Some(number @ Numbered::FromNote(..)) = &item.number {
        for (row, y) in rows.iter().zip(note_area.y..) {
            link(canvas, look, (x, y, row), number, numbers);
        }
    }
    y += note_area.height;
    hits.note = Some((note_area, note)).filter(|(area, _)| !area.is_empty());
    let height = height - rows.len();
    let (is_log, grows) = (item.is_log(), item.grows());

    let said = match details.text() {
        None | Some(TextState::Reading) => "Reading…".to_owned(),
        Some(TextState::Failed(error)) => format!("Could not read it: {error}"),
        Some(TextState::Ready(pagers)) => {
            match (pagers[usize::from(stderr)].doc.is_empty(), is_log, grows) {
                (false, ..) => String::new(),
                (true, true, true) => "Nothing was printed yet.".to_owned(),
                (true, true, false) => "Nothing was printed.".to_owned(),
                (true, false, _) => "Git shows no difference.".to_owned(),
            }
        }
    };
    if !said.is_empty() {
        for (line, y) in wrap(&said, room, height).iter().zip(y..) {
            canvas.put(x, y, line, theme.fg(Hue::Dim));
        }
        return;
    }
    let search = details.search.clone();
    let issue = details.issue();
    let still = still_in(&mut selection, Place::Text);
    let (pager, span) = match (still, details.pager()) {
        (Some(still), _) => still,
        (None, Some(pager)) => (pager, None),
        (None, None) => return,
    };
    let inside = Rect {
        x: area.x + 1,
        y,
        width: area.width - 2,
        height: area.bottom() - 1 - y,
    };
    hits.body = Some(text_in(inside));
    let marks = (search.as_deref(), span);
    let hint = pager_rows(canvas, inside, pager, marks, theme);
    if let Some(issue) = issue {
        link_lines(canvas, look, (text_in(inside), pager), &issue, numbers);
    }
    edge_hint(canvas, area, &hint, theme);
}

/// Draws the `rows` of what is said above the text from the top of `area` on, or what
/// stands still of it. Returns where they are.
fn draw_note(
    canvas: &mut Canvas<'_>,
    area: Rect,
    rows: &[String],
    still: Option<(&mut Pager, Option<Span>)>,
    theme: Theme,
) -> Rect {
    let style = theme.bold(Hue::Yellow);
    let area = Rect {
        height: u16::try_from(rows.len()).unwrap_or(u16::MAX),
        ..area
    };
    let ground = Rect {
        x: area.x - 1,
        width: area.width + 2,
        ..area
    };
    canvas.fill(ground, theme.ground(Hue::Note));
    if let Some((pager, span)) = still {
        let rows = pager.view(usize::from(area.width), rows.len(), None);
        for (row, y) in rows.iter().zip(area.y..) {
            text_row(canvas, (area.x, y), row, span.as_ref(), style, theme);
        }
    } else {
        for (row, y) in rows.iter().zip(area.y..) {
            canvas.put(area.x, y, row, style);
        }
    }
    area
}

/// The text that stands still in `place` while something is selected there, and what is.
pub(crate) fn still_in<'a>(
    selection: &'a mut Option<&mut Selection>,
    place: Place,
) -> Option<(&'a mut Pager, Option<Span>)> {
    let selection = selection.as_mut().filter(|it| it.place == place)?;
    let span = selection.span();
    Some((selection.pager()?, span))
}

/// Where the text is in `area`, which has an empty column at each side.
pub(crate) fn text_in(area: Rect) -> Rect {
    Rect {
        x: area.x + 1,
        width: area.width.saturating_sub(2),
        ..area
    }
}

/// Draws the part of `pager` that is in view in `area`, with an empty column at each
/// side, and with what was looked for and what is selected. Returns which lines these
/// are, or nothing if they are all.
pub(crate) fn pager_rows(
    canvas: &mut Canvas<'_>,
    area: Rect,
    pager: &mut Pager,
    (search, span): (Option<&str>, Option<Span>),
    theme: Theme,
) -> String {
    let area = text_in(area);
    if area.is_empty() {
        return String::new();
    }
    let rows = pager.view(usize::from(area.width), usize::from(area.height), search);
    let mut last = None;
    for (row, y) in rows.iter().zip(area.y..) {
        let (style, ground) = line_style(theme, pager.doc.line_kind(row.line));
        if let Some(ground) = ground {
            let row = Rect {
                y,
                height: 1,
                ..area
            };
            canvas.fill(row, theme.ground(ground));
        }
        if pager.points_at(row.line) && last != Some(row.line) {
            canvas.put(area.x - 1, y, "▸", theme.bold(Hue::Yellow));
        }
        last = Some(row.line);
        text_row(canvas, (area.x, y), row, span.as_ref(), style, theme);
    }
    let total = pager.doc.len();
    match (rows.first(), rows.last()) {
        (Some(first), Some(last)) if first.line > 0 || last.line + 1 < total => {
            format!("{}-{} of {total}", first.line + 1, last.line + 1)
        }
        _ => String::new(),
    }
}

/// A row of the text, with what was found and what is selected in it.
fn text_row(
    canvas: &mut Canvas<'_>,
    (mut x, y): (u16, u16),
    row: &TextRow,
    span: Option<&Span>,
    style: Style,
    theme: Theme,
) {
    for (at, grapheme) in row.text.graphemes(true).enumerate() {
        let found = row.found.iter().any(|range| range.contains(&at));
        let spot = Spot {
            line: row.line,
            at: row.from + at,
        };
        let style = if span.is_some_and(|span| span.contains(&spot)) {
            theme.selected()
        } else if found {
            theme.filled(Hue::Yellow)
        } else {
            style
        };
        x += canvas.put(x, y, grapheme, style);
    }
}

#[cfg(test)]
mod tests {
    use nook_core::task::TaskState;
    use ratatui::buffer::Buffer;

    use super::*;
    use crate::fixtures::{app, task, text};
    use crate::motion::Mark;
    use crate::theme::Scheme;

    #[test]
    fn a_long_reason_ends_one_column_before_the_end_of_the_status_line() {
        let app = app(Scheme::Plain, vec![task(1, TaskState::Passed, "", 1)]);
        let row = Rect::new(0, 0, 30, 1);
        let mut buffer = Buffer::empty(row);
        let status = Status {
            mark: Mark::Still("✓"),
            name: "ready",
            more: "a".repeat(40),
            next: String::new(),
        };
        let mut canvas = Canvas::new(&mut buffer);
        let buttons = (Hue::Green, &[][..]);
        let mut hits = ButtonHits::new();
        let more = status_line(&mut canvas, row, &status, buttons, app.look(), &mut hits);
        let said = format!("{}…", "a".repeat(18));
        assert_eq!(more.at(), (10, 0, said.as_str()));
        assert_eq!(text(&buffer).trim_end(), format!(" ✓ ready  {said}"));
    }
}
