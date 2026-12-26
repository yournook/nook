//! Drawing the details of a task, as a dialog over the board.

use std::time::SystemTime;

use nook_client::clock::Now;
use nook_core::event::{Signal, Subject};
use nook_core::pull_request::{PullRequestState, PullRequestUnreachable};
use nook_core::task::Task;
use nook_core::task::TaskState;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_segmentation::UnicodeSegmentation;

use crate::action::Action;
use crate::app::{App, Bottom, Group, Layout, Link};
use crate::canvas::{Canvas, THIN};
use crate::card::{PROJECT_NAME, Standing, age, steps, title, waits_on_pull_request};
use crate::details::{Details, Item, Looked, Pane, Status, TextState, Tone, fit_about};
use crate::doc::{LineKind, Pager, Row as TextRow};
use crate::motion::{Mark, Motion};
use crate::number::{Numbered, link, link_in_title, link_lines};
use crate::parts::{Button, columns, scrolled};
use crate::project_group::Card;
use crate::reach;
use crate::select::{Place, Selection, Span, Spot};
use crate::talk;
use crate::text::{fit, fit_end, wrap_between_words};
use crate::theme::{Hue, Theme};
use crate::ui::{Area, Does, Ui};
use crate::view::more;

/// How wide the list is beside the text.
const LIST_WIDTH: u16 = 46;

/// How tall the list is above the text.
const LIST_HEIGHT: u16 = 9;

/// The rows under the head from which the actions have a row of their own.
const ROWS_FOR_ACTIONS: u16 = 22;

/// Where the task is among those that need the user, or its mark.
fn place_of(card: Card, mark: Mark, waiting: &[Card], motion: Motion) -> String {
    match waiting.iter().position(|&other| other == card) {
        Some(at) => format!("{} of {}", at + 1, waiting.len()),
        None => motion.symbol(mark).to_owned(),
    }
}

/// Draws the details of `app` over the faded `screen`. Returns the last row in the
/// frame, with an empty one above it for a message. Draws nothing if there is no
/// room or no details are open.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<Rect> {
    let board = app.board();
    let project = app.names(app.spaces.shown());
    let has_page = app.page().is_some();
    let space = app.spaces.shown();
    let details = app.details.as_mut()?;
    let overview = space.live.task(details.task)?;
    let frame = frame_in(screen, app.layout, &space.link)?;
    let Standing { mark, hue, .. } = Standing::of(overview);
    let waiting = board.column(Group::NeedsYou);
    let card = Card {
        space: space.number,
        task: overview.id,
    };
    let others_wait = waiting.iter().any(|&other| other != card);
    let now = Now {
        at: app.clock,
        zone: &app.zone,
    };
    let head = Head {
        overview,
        project,
        place: place_of(card, mark, waiting, ui.look.motion),
        run: None,
        missing: { details.reading.results.as_ref() }
            .and_then(|results| reach::missing(&results.details)),
        hue,
        status: Status::of(overview, details, &space.looked, now),
        status_hue: hue,
        next: (others_wait && overview.state != TaskState::NeedsReview)
            .then(|| Button::new(KeyCode::Tab, "tab", "next task")),
    };
    let (mut body, last_row) = window(ui, screen, frame, &head, app.clock);

    let has_room = body.height >= ROWS_FOR_ACTIONS;
    let is_small = |action: Action| {
        matches!(
            action,
            Action::Change
                | Action::Prompt
                | Action::NoResume
                | Action::Recheck
                | Action::Close
                | Action::Drop
        ) || action.is_beside_a_decision(overview)
    };
    let (large, small): (Vec<Action>, Vec<Action>) = Action::offered(overview)
        .into_iter()
        .partition(|&action| has_room && !is_small(action));
    // What the user is to look at on GitHub is a button of its own.
    let page_is_large = has_page && waits_on_pull_request(overview) && has_room;
    let large = if has_room {
        let reasons = details.signals(&space.looked).0;
        large_buttons(overview, &large, reasons, page_is_large)
    } else {
        Vec::new()
    };
    let row_of_large = body.take_bottom(u16::from(!large.is_empty()));
    let (list, text) = areas(body, app.layout);
    let parts = &mut ui.within(body);
    draw_list(parts, list, details, &space.looked, hue);
    draw_text(parts, text, details, app.clock, app.selection.as_mut());
    // A frame without a body has its status in the last row.
    if frame.height > 4 && !matches!(app.bottom, Bottom::Find(_) | Bottom::Command(_)) {
        ui.buttons(row_of_large.inset(), &large);
        let small = small_buttons(overview, &small, has_room);
        let (all, moves) = keys_of(details, small, others_wait, has_page && !page_is_large);
        ui.foot(last_row, &all, moves);
    }
    Some(last_row)
}

/// The buttons of `actions` for the last row, and of the conversation and of a merge that is
/// not possible now if they are not large. The latter is where that of a possible one would be.
fn small_buttons(overview: &Task, actions: &[Action], others_are_large: bool) -> Vec<Button> {
    let (talk, merge_waits) = if others_are_large {
        (None, None)
    } else {
        let merge_waits = Action::merge_that_waits(overview, true);
        (talk::button(overview), merge_waits)
    };
    let ends = |action: &&Action| matches!(action, Action::Close | Action::Drop);
    let mut all = talk::buttons_with(talk, overview, actions);
    let before = actions.iter().take_while(|action| !ends(action)).count();
    let at = all.len() - (actions.len() - before);
    all.splice(at..at, merge_waits);
    all
}

/// Whether the pull request that Nook opened for the task is still open, or no
/// answer of GitHub says it is not. A push goes to an open one only.
fn pull_request_is_open(overview: &Task) -> bool {
    let status = overview.pull_request_status.as_ref();
    status.is_none_or(|status| status.state == PullRequestState::Open)
}

/// Where the details are, if there is room for them.
pub(crate) fn frame_in(screen: Rect, layout: Layout, link: &Link) -> Option<Rect> {
    // The notice under the head stays in view.
    let notice = !matches!(link, Link::Connecting | Link::Live);
    let (side, top, bottom) = match layout {
        Layout::List => (1, 1 + u16::from(notice), 1),
        Layout::Columns => (4, 2, 2),
    };
    let mut frame = screen;
    frame.take_left(side);
    frame.take_right(side);
    frame.take_top(top);
    frame.take_bottom(bottom);
    (frame.width >= 4 && frame.height >= 4).then_some(frame)
}

/// Where the list and the text are.
fn areas(body: Rect, layout: Layout) -> (Rect, Rect) {
    let mut text = body;
    let list = match layout {
        Layout::List => text.take_top(LIST_HEIGHT.min(body.height / 2 + 1)),
        Layout::Columns => {
            let list = text.take_left(LIST_WIDTH.min(body.width / 2));
            text.take_left(1);
            list
        }
    };
    (list, text)
}

/// The filled buttons of the details: for `actions`, for the conversation, for a merge that
/// is not possible now, and for the page on GitHub if it `has_page`. The task has `reasons`
/// things for the user.
fn large_buttons(
    overview: &Task,
    actions: &[Action],
    reasons: usize,
    has_page: bool,
) -> Vec<Button> {
    let pushes = overview.pull_request.is_some() && pull_request_is_open(overview);
    let name = |action| match action {
        Action::PullRequest if pushes => "Push to the pull request".to_owned(),
        Action::PullRequest => "Open a pull request".to_owned(),
        Action::Approve if reasons > 1 => format!("Approve all {reasons}"),
        Action::Approve => "Approve".to_owned(),
        Action::Reject => "Reject".to_owned(),
        Action::Stop => "Stop".to_owned(),
        Action::Change => "Change".to_owned(),
        Action::Prompt => "Edit".to_owned(),
        Action::NoResume => "Do not resume".to_owned(),
        Action::Fix => "Fix".to_owned(),
        Action::RerunCi => "Run CI again".to_owned(),
        Action::Resume => "Resume".to_owned(),
        Action::Retry => "Retry".to_owned(),
        Action::Update => "Update".to_owned(),
        Action::Recheck => "Check again".to_owned(),
        Action::Merge => "Merge".to_owned(),
        Action::Close => "Close the pull request".to_owned(),
        Action::Drop => "Drop".to_owned(),
    };
    let button = |&action: &Action| {
        let key = KeyCode::Char(action.key());
        Button::new(key, action.label(), name(action)).filled(action.hue())
    };
    let mut all: Vec<Button> = actions.iter().map(button).collect();
    all.extend(Action::merge_that_waits(overview, false));
    if talk::button(overview).is_some() {
        // A conversation that is open comes before the actions, and a new one after them.
        let (at, name) = if talk::is_open(overview) {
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
    all
}

/// What can be done in the details, and the keys that only move.
fn keys_of(
    details: &Details,
    actions: Vec<Button>,
    others_wait: bool,
    has_page: bool,
) -> (Vec<Button>, &'static str) {
    let moves = match details.pane {
        Pane::List => "j k move  ctrl+d ctrl+u scroll  / find",
        Pane::Text => "j k scroll  g G first, last  / find",
    };
    let is_last = details.pane == Pane::List && details.came_from().is_none();
    let close = if is_last { "close" } else { "back" };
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

/// What the window of a task says above its parts.
pub(crate) struct Head<'a> {
    pub(crate) overview: &'a Task,
    /// The label of its project, on the board of a group.
    pub(crate) project: Option<String>,
    /// What is before the title.
    pub(crate) place: String,
    /// Which run it is, if that is said.
    pub(crate) run: Option<u32>,
    /// Which projects its agent started without, if it was to read them.
    pub(crate) missing: Option<String>,
    /// The color of the frame and the title.
    pub(crate) hue: Hue,
    pub(crate) status: Status,
    pub(crate) status_hue: Hue,
    /// What the user can do about the status.
    pub(crate) next: Option<Button>,
}

/// Draws the window of a task in `frame`, with its `head`. Returns the area for its parts,
/// and the last row in the frame, with an empty one above it for a message.
pub(crate) fn window(
    ui: &mut Ui<'_>,
    screen: Rect,
    frame: Rect,
    head: &Head<'_>,
    now: SystemTime,
) -> (Rect, Rect) {
    let mut body = ui.window(screen, frame, ("", head.hue));
    top_line(ui, frame, head, now);
    let last = body.row(body.height - 1);
    let mut ui = ui.within(body);
    reach::take_line(&mut ui, &mut body, head.overview, head.missing.as_deref());
    steps_line(&mut ui, body.take_top(1), head);
    status_line(&mut ui, body.take_top(1), head);
    body.take_bottom(2);
    (body, last)
}

/// The title, the number, the run if it is given, and the age of the task, in the upper
/// edge of `frame`.
fn top_line(ui: &mut Ui<'_>, frame: Rect, head: &Head<'_>, now: SystemTime) {
    let (theme, overview) = (ui.theme(), head.overview);
    let mut row = frame.row(0);
    row.take_left(2);
    // The button of the help and the cross.
    row.take_right(9);
    let age = age(overview.state_since, now);
    let run = head
        .run
        .map_or(String::new(), |run| format!("run {run} · "));
    let project =
        { head.project.as_ref() }.map_or_default(|name| format!("{} · ", fit(name, PROJECT_NAME)));
    let right = format!(" task {} · {project}{run}{age} ", overview.id);
    // The title keeps ten columns, and the line of the frame is seen around the rest.
    if row.width >= columns(&right) + 15 {
        row.take_right(1);
        let at = row.take_right(columns(&right));
        ui.canvas.put(at.x, at.y, &right, theme.fg(Hue::Dim));
        row.take_right(2);
    }
    if row.width > 2 {
        let heading = format!("{}  {}", head.place, title(overview));
        let heading = format!(" {} ", fit(&heading, usize::from(row.width) - 2));
        ui.canvas.put(row.x, row.y, &heading, theme.bold(head.hue));
    }
}

/// The steps of the task, and what comes next.
fn steps_line(ui: &mut Ui<'_>, row: Rect, head: &Head<'_>) {
    let theme = ui.theme();
    let mut row = row.inset();
    let steps = steps(head.overview, ui.look, " ");
    for (at, (step, style)) in steps.iter().enumerate() {
        if at > 0 {
            ui.canvas.put(row.x, row.y, " ─ ", theme.fg(Hue::Line));
            row.take_left(3);
        }
        let width = ui.canvas.put(row.x, row.y, step, *style);
        row.take_left(width);
    }
    row.take_left(2);
    let next = &head.status.next;
    if columns(next) <= row.width {
        ui.put_last(&mut row, next, theme.fg(Hue::Dim));
    }
}

/// Where the task stands.
fn status_line(ui: &mut Ui<'_>, mut row: Rect, head: &Head<'_>) {
    let (theme, status) = (ui.theme(), &head.status);
    ui.fill(row, Hue::Panel);
    row.take_left(1);
    let name = format!("{} {}", ui.look.motion.symbol(status.mark), status.name);
    // Where the task stands is more important than the button.
    let mut said = row.take_left(columns(&name) + 2 + columns(&status.more).min(20));
    if let Some(next) = &head.next {
        let button = row.take_right(next.width() + 1);
        ui.buttons(button, std::slice::from_ref(next));
    }
    said.width += row.width;
    said.take_right(1);
    ui.put_next(&mut said, &name, theme.bold(head.status_hue));
    said.take_left(2);
    let to = Numbered::in_reason(head.overview);
    ui.put_linked(&mut said, &status.more, theme.fg(Hue::Text), to.as_ref());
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

fn draw_list(ui: &mut Ui<'_>, area: Rect, details: &mut Details, looked: &Looked, hue: Hue) {
    let theme = ui.theme();
    let border = pane_border(theme, details.pane == Pane::List, hue);
    ui.hits.push((area, Does::Pane(Pane::List)));
    let inside = ui.titled(area, (&THIN, border), ("task", hue));
    let height = usize::from(inside.height);
    let room = usize::from(inside.width).saturating_sub(2);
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
                // The end of a path matters most, and the beginning of a reason.
                let fit = if item.is_refused() { fit } else { fit_end };
                Row::About(at, fitted.unwrap_or_else(|| fit(about, room - 2)))
            });
            rows.extend(about);
            at += 1;
        }
    }
    let is_chosen = |row: &Row<'_>| match row {
        Row::Heading(..) => false,
        Row::Item(at, _) | Row::About(at, _) => Some(*at) == chosen,
    };
    let first_chosen = rows.iter().position(is_chosen);
    let kept = first_chosen.map(|from| {
        let to = rows.iter().rposition(is_chosen).unwrap_or(from);
        // The heading goes with the first item under it.
        let has_heading = from > 0 && matches!(rows[from - 1], Row::Heading(..));
        from - usize::from(has_heading)..=to
    });
    let first = scrolled(details.scroll, kept, height, rows.len());

    for (row, area) in rows.iter().skip(first).zip(inside.rows()) {
        let is_chosen = is_chosen(row);
        if let Row::Item(at, _) | Row::About(at, _) = row {
            ui.hits.push((area, Does::Item(*at)));
            ui.row_ground(area, is_chosen);
        }
        let mut line = area.inset();
        match row {
            Row::Heading(title, tone) => {
                ui.put(line, title, theme.bold(tone.hue()));
            }
            Row::About(_, about) => {
                line.take_left(2);
                ui.put(line, about, theme.fg(Hue::Text));
            }
            Row::Item(_, item) => {
                let (pointer, hue) = match item.signal() {
                    Some(_) if is_chosen => ("▸", Hue::Yellow),
                    None if is_chosen => ("▸", Hue::Blue),
                    Some(signal) if details.was_looked_at(signal, looked) => ("○", Hue::Dim),
                    Some(_) => ("●", Hue::Yellow),
                    None => ("", Hue::Dim),
                };
                ui.put(line, pointer, theme.fg(hue));
                line.take_left(2);
                item_line(ui, line, item, is_chosen);
            }
        }
    }
    let below = rows.len().saturating_sub(first + height);
    if first > 0 || below > 0 {
        ui.hint(area, &more(first, below));
    }
    if rows.is_empty() {
        let text = details.reading.failure.as_ref().map_or_else(
            || "Reading the results…".to_owned(),
            |failure| format!("Could not read the results: {failure}"),
        );
        ui.put_lines(inside.inset(), &text, theme.fg(Hue::Dim));
    }
    details.scroll = first;
}

/// The line of an item in `row`.
fn item_line(ui: &mut Ui<'_>, mut row: Rect, item: &Item, chosen: bool) {
    let (theme, motion) = (ui.theme(), ui.look.motion);
    let mut style = match item.signal() {
        Some(_) => theme.bold(Hue::Yellow),
        None if chosen => theme.bold(Hue::Text),
        None if item.is_dim => theme.fg(Hue::Dim),
        None => theme.fg(Hue::Text),
    };
    if let Some((mark, tone)) = item.mark {
        ui.put(row, motion.symbol(mark), theme.bold(tone.hue()));
        if tone == Tone::Bad {
            style = style.patch(theme.fg(Hue::Red));
        }
        row.take_left(2);
    }
    // The text of a note is from the agent, so a number in it is no link.
    let (beside, in_text) = match item.number.as_ref() {
        Some(number @ Numbered::FromNote(..)) => (Some(number), None),
        number => (None, number),
    };
    let dim = theme.fg(Hue::Dim);
    let runs = item.runs_since.map(|since| motion.running_for(since));
    let time = runs.or_else(|| item.found_at.map(|since| motion.ago(since)));
    let right = time.as_deref().unwrap_or(&item.right);
    let right = fit(right, usize::from(row.width / 3));
    if !right.is_empty() {
        let mut at = row.take_right(columns(&right));
        ui.put_linked(&mut at, &right, dim, beside);
        row.take_right(2);
    }
    let room = usize::from(row.width);
    let text = if item.is_path() {
        fit_end(&item.text, room)
    } else {
        fit(&item.text, room)
    };
    ui.put_linked(&mut row, &text, style, in_text);
    // What a note says is on the next line, and so is how many tests moved or refs changed.
    let is_below = |signal: &&Signal| {
        matches!(
            signal.subject,
            Some(Subject::Note { .. } | Subject::MovedTests { .. } | Subject::Refs { .. })
        )
    };
    if let Some(signal) = item.signal().filter(|signal| !is_below(signal)) {
        row.take_left(2);
        ui.put(row, &signal.detail, dim);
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
    ui: &mut Ui<'_>,
    area: Rect,
    details: &mut Details,
    now: SystemTime,
    mut selection: Option<&mut Selection>,
) {
    let theme = ui.theme();
    let border = pane_border(theme, details.pane == Pane::Text, Hue::Blue);
    ui.hits.push((area, Does::Pane(Pane::Text)));
    let Some(item) = details.current() else {
        ui.canvas.frame(area, &THIN, border);
        return;
    };
    let stderr = details.shows_stderr();
    let stream = match (item.is_log(), stderr) {
        (false, _) => "",
        (true, false) => ", standard output",
        (true, true) => ", standard error",
    };
    let title = format!("{}{stream}", item.title);
    let mut inside = ui.titled(area, (&THIN, border), (&title, Hue::Blue));
    if let Some(number) = &item.number {
        link_in_title(ui, (area, &title), number);
    }
    let room = inside.inset();
    if room.is_empty() {
        return;
    }
    let most = usize::from(inside.height / 2);
    let rows = wrap_between_words(&details.note(now), room.width.into(), most);
    let note = inside.take_top(u16::try_from(rows.len()).unwrap_or(u16::MAX));
    let from_note = item
        .number
        .as_ref()
        .filter(|number| matches!(number, Numbered::FromNote(..)));
    draw_note(
        ui,
        note,
        &rows,
        still_in(&mut selection, Place::Note),
        from_note,
    );

    let said = match details.text() {
        None | Some(TextState::Reading) => "Reading…".to_owned(),
        Some(TextState::Failed(error)) => format!("Could not read it: {error}"),
        Some(TextState::Ready(pagers)) => {
            let is_empty = pagers[usize::from(stderr)].doc.is_empty();
            match (is_empty, item.is_log(), item.grows()) {
                (false, ..) => String::new(),
                (true, true, true) => "Nothing was printed yet.".to_owned(),
                (true, true, false) => "Nothing was printed.".to_owned(),
                (true, false, _) if item.has_operations() => {
                    "The agent has reported no operation yet.".to_owned()
                }
                (true, false, _) => "Git shows no difference.".to_owned(),
            }
        }
    };
    if !said.is_empty() {
        ui.put_lines(inside.inset(), &said, theme.fg(Hue::Dim));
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
    let text = inside.inset();
    ui.hits.push((text, Does::Text(Place::Text)));
    let marks = (search.as_deref(), span);
    let hint = pager_rows(ui, inside, pager, marks);
    if let Some(issue) = issue {
        link_lines(ui, text, pager, &issue);
    }
    ui.hint(area, &hint);
}

/// Draws the `rows` of what is said above the text in `area`, or what stands still of it.
/// The number of `to` in them can be clicked.
fn draw_note(
    ui: &mut Ui<'_>,
    area: Rect,
    rows: &[String],
    still: Option<(&mut Pager, Option<Span>)>,
    to: Option<&Numbered>,
) {
    if rows.is_empty() {
        return;
    }
    let theme = ui.theme();
    let style = theme.bold(Hue::Yellow);
    ui.fill(area, Hue::Note);
    let area = area.inset();
    ui.hits.push((area, Does::Text(Place::Note)));
    if let Some((pager, span)) = still {
        let still = pager.view(usize::from(area.width), rows.len(), None);
        for (row, at) in still.iter().zip(area.rows()) {
            let at = (at.x, at.y);
            text_row(&mut ui.canvas, at, row, span.as_ref(), style, theme);
        }
    } else {
        for (row, at) in rows.iter().zip(area.rows()) {
            ui.put(at, row, style);
        }
    }
    if let Some(to) = to {
        for (row, at) in rows.iter().zip(area.rows()) {
            link(&mut ui.canvas, ui.look, (at.x, at.y, row), to, ui.hits);
        }
    }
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

/// Draws the part of `pager` that is in view in `area`, with an empty column at each
/// side, and with what was looked for and what is selected. Returns which lines these
/// are, or nothing if they are all.
pub(crate) fn pager_rows(
    ui: &mut Ui<'_>,
    area: Rect,
    pager: &mut Pager,
    (search, span): (Option<&str>, Option<Span>),
) -> String {
    let theme = ui.theme();
    let area = area.inset();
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
            ui.fill(row, ground);
        }
        if pager.points_at(row.line) && last != Some(row.line) {
            ui.canvas.put(area.x - 1, y, "▸", theme.bold(Hue::Yellow));
        }
        last = Some(row.line);
        text_row(
            &mut ui.canvas,
            (area.x, y),
            row,
            span.as_ref(),
            style,
            theme,
        );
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
    use crate::fixtures::{app, draw_in, task, text};
    use crate::motion::Mark;
    use crate::theme::Scheme;

    #[test]
    fn a_long_reason_ends_one_column_before_the_end_of_the_status_line() {
        let app = app(Scheme::Plain, vec![task(1, TaskState::Passed, "", 1)]);
        let row = Rect::new(0, 0, 30, 1);
        let mut buffer = Buffer::empty(row);
        let head = Head {
            overview: &task(1, TaskState::Passed, "", 1),
            project: None,
            place: String::new(),
            run: None,
            missing: None,
            hue: Hue::Green,
            status: Status {
                mark: Mark::Still("✓"),
                name: "ready",
                more: "a".repeat(40),
                next: String::new(),
            },
            status_hue: Hue::Green,
            next: None,
        };
        draw_in(&mut buffer, app.look(), |ui| status_line(ui, row, &head));
        let said = format!("{}…", "a".repeat(18));
        assert_eq!(text(&buffer).trim_end(), format!(" ✓ ready  {said}"));
    }
}
