//! Drawing the details of a task, as a dialog over the board.

use std::time::SystemTime;

use nook_client::clock::Now;
use nook_core::pull_request::{PullRequestState, PullRequestUnreachable};
use nook_core::task::Task;
use nook_core::task::TaskState;
use nook_core::ui_settings::{KeyAction, Keys, Window};
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_segmentation::UnicodeSegmentation;

use crate::action::Action;
use crate::app::{App, Bottom, Group, Layout, Link};
use crate::canvas::{Canvas, THIN};
use crate::card::{PROJECT_NAME, Standing, age, steps, title};
use crate::details::{Details, Item, LOOK_AT, Looked, Pane, Status, TextState, Tone, fit_about};
use crate::doc::{LineKind, Pager, Row as TextRow};
use crate::keys::{Press, label, moving, with_find};
use crate::motion::{Mark, Motion};
use crate::number::{Numbered, link, link_in_title, link_lines};
use crate::parts::{Button, columns, scrolled};
use crate::project_group::Card;
use crate::reach;
use crate::select::{Place, Selection, Span, Spot};
use crate::talk;
use crate::text::{fit, fit_end, wrap_between_words};
use crate::theme::{Hue, Theme};
use crate::then::Then;
use crate::ui::{Area, Does, Ui};
use crate::view::more;

/// How wide the list is beside the text.
const LIST_WIDTH: u16 = 46;

/// How tall the list is above the text.
const LIST_HEIGHT: u16 = 9;

/// The rows of a screen from which the actions have a row of their own.
const ROWS_WITH_ACTIONS: u16 = 26;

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
    let keys = &app.settings.keys().on(Window::Details);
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
        status: Status::of(overview, details, &space.looked, now, keys),
        status_hue: hue,
        next: (others_wait && overview.state != TaskState::NeedsReview)
            .then(|| Button::of(keys, KeyAction::NextNeeding, "next task")),
    };
    let (mut body, last_row) = window(ui, screen, frame, &head, app.clock);

    let has_room = screen.height >= ROWS_WITH_ACTIONS;
    let then = Then::of(details, overview, &space.looked, has_page, keys);
    let (large, small): (Vec<Action>, Vec<Action>) = Action::offered(overview)
        .into_iter()
        .partition(|&action| has_room && !action.is_small(overview));
    // Until it was read what helps, no button is the one to press.
    let needs_you = !overview.causes().is_empty();
    let large = if has_room {
        large_buttons(overview, &large, !needs_you, keys)
    } else {
        Vec::new()
    };
    let rows = match (has_room, needs_you) {
        (false, _) => 0,
        (true, true) => 2,
        (true, false) => u16::from(!large.is_empty()),
    };
    let row_of_large = body.take_bottom(rows);
    let (list, text) = areas(body, app.layout);
    let parts = &mut ui.within(body);
    draw_list(parts, list, details, &space.looked, hue);
    let hint = draw_text(parts, text, details, now, app.selection.as_mut());
    let goes_on = label(keys, KeyAction::Open);
    let edge = (goes_on.as_str(), hint.as_str());
    draw_next(parts, text, details, &space.looked, then.as_ref(), edge);
    // A frame without a body has its status in the last row.
    if frame.height > 4 && !matches!(app.bottom, Bottom::Find(_) | Bottom::Command(_)) {
        let (small, page_is_small) = if let Some(then) = &then {
            if has_room {
                then.draw(ui, row_of_large);
            }
            (then.small(has_room), false)
        } else {
            let mut row = row_of_large.inset();
            let mut large = large.iter();
            while large.next().is_some_and(|it| ui.large_button(&mut row, it)) {}
            let small = small_buttons(overview, &small, has_room, keys);
            (small, has_page)
        };
        let (all, moves) = keys_of(details, small, (others_wait, page_is_small), keys);
        let mut row = last_row;
        if let Some(then) = then.filter(|_| !has_room && ui.look.has_hints) {
            ui.fill(row, Hue::Panel);
            row.take_left(2);
            then.keys(ui, &mut row);
            row.take_left(1);
        }
        ui.hints(row, &all, &moves);
    }
    Some(last_row)
}

/// The buttons of `actions` for the last row, and of the conversation and of a merge that is
/// not possible now if they are not large. The latter is where that of a possible one would be.
fn small_buttons(
    overview: &Task,
    actions: &[Action],
    others_are_large: bool,
    keys: &Keys,
) -> Vec<Button> {
    let (talk, merge_waits) = if others_are_large {
        (None, None)
    } else {
        let merge_waits = Action::waiting_merge(overview, true, keys);
        (talk::button(overview, keys), merge_waits)
    };
    let ends = |action: &&Action| matches!(action, Action::Close | Action::Drop);
    let mut all = talk::buttons_with(talk, overview, actions, keys);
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

/// What the large button for `action` is called. The task has `reasons` things for the user.
pub(crate) fn name_of(action: Action, overview: &Task, reasons: usize) -> String {
    let pushes = overview.pull_request.is_some() && pull_request_is_open(overview);
    match action {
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
    }
}

/// The large buttons of a task for which nothing is said to be the best: for `actions`, for the
/// conversation, and for a merge that is not possible now.
fn large_buttons(
    overview: &Task,
    actions: &[Action],
    are_filled: bool,
    keys: &Keys,
) -> Vec<Button> {
    let fill = |button: Button, hue| {
        if are_filled {
            button.filled(hue)
        } else {
            button
        }
    };
    let button = |&action: &Action| {
        let name = name_of(action, overview, 0);
        fill(Button::of(keys, action.key(), name), action.hue())
    };
    let mut all: Vec<Button> = actions.iter().map(button).collect();
    all.extend(Action::waiting_merge(overview, false, keys));
    if talk::is_possible(overview) {
        // A conversation that is open comes before the actions, and a new one after them.
        let (at, name) = if talk::is_open(overview) {
            (0, "Go on talking")
        } else {
            (all.len(), "Talk to the agent")
        };
        let talk = Button::of(keys, KeyAction::Talk, name);
        all.insert(at, fill(talk, Hue::Mauve));
    }
    all
}

/// What can be done in the details, and the keys that only move.
fn keys_of(
    details: &Details,
    actions: Vec<Button>,
    (others_wait, has_page): (bool, bool),
    keys: &Keys,
) -> (Vec<Button>, String) {
    use KeyAction::{Down, First, HalfDown, HalfUp, Last, Up};
    let steps = |does| moving(keys, [Down, Up], does);
    let half = || moving(keys, [HalfDown, HalfUp], "scroll");
    let moves = match details.pane {
        Pane::List if details.has_reasons() => [steps("reason"), half()],
        Pane::List => [steps("move"), half()],
        Pane::Text => [steps("scroll"), moving(keys, [First, Last], "first, last")],
    };
    let moves = with_find(keys, &moves);
    let is_last = details.pane == Pane::List && details.came_from().is_none();
    let close = if is_last { "close" } else { "back" };
    let mut all = vec![
        Button::of(keys, KeyAction::Menu, "keys"),
        Button::of(keys, KeyAction::Back, close),
    ];
    if details.search.is_some() {
        all.push(Button::of(keys, KeyAction::NextMatch, "next match"));
    }
    if others_wait {
        all.push(Button::of(keys, KeyAction::NextNeeding, "next"));
    }
    // What gives the task up is the last one.
    let gives_up = |button: &Button| button.press() == Press::Do(KeyAction::Drop);
    let (last, actions): (Vec<Button>, Vec<Button>) = actions.into_iter().partition(gives_up);
    all.extend(actions);
    if details.has_other_stream() {
        let other = if details.shows_stderr() {
            "stdout"
        } else {
            "stderr"
        };
        all.push(Button::of(keys, KeyAction::OtherOutput, other));
    }
    if has_page {
        all.push(Button::of(keys, KeyAction::Page, "GitHub"));
    }
    all.push(Button::of(keys, KeyAction::Asked, "task"));
    all.extend(last);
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
    body.take_bottom(ui.last_rows());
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
                let fit = if item.is_about_a_sentence() {
                    fit
                } else {
                    fit_end
                };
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
                ui.put_next(&mut line, title, theme.bold(tone.hue()));
                if *title == LOOK_AT {
                    line.take_left(2);
                    draw_seen(ui, line, &details.seen(looked));
                }
            }
            Row::About(_, about) => {
                line.take_left(2);
                ui.put(line, about, theme.fg(Hue::Text));
            }
            Row::Item(_, item) => {
                let (pointer, hue) = match item.reason {
                    Some(_) if is_chosen => ("▸", Hue::Yellow),
                    None if is_chosen => ("▸", Hue::Blue),
                    Some(_) if details.was_looked_at(item, looked) => ("○", Hue::Dim),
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

/// Draws a part of a bar for each reason, thick if it was `seen`, and how many were. Without room
/// for the bar, there is only the number.
fn draw_seen(ui: &mut Ui<'_>, mut row: Rect, seen: &[bool]) {
    let theme = ui.theme();
    let count = seen.iter().filter(|seen| **seen).count();
    let said = format!("{count} of {}", seen.len());
    let room = usize::from(row.width).saturating_sub(usize::from(columns(&said)) + 2);
    let wide = (1..=2).rev().find(|wide| wide * seen.len() <= room);
    if let Some(wide) = wide {
        for seen in seen {
            let (part, hue) = if *seen {
                ("━", Hue::Yellow)
            } else {
                ("─", Hue::Line)
            };
            ui.put_next(&mut row, &part.repeat(wide), theme.fg(hue));
        }
        row.take_left(2);
    }
    ui.put(row, &said, theme.fg(Hue::Dim));
}

/// Says in the lower edge of the text in `area` which reason is next, or what comes after the last
/// one. The key that goes there is before it, and a `hint` is at the right end of that edge.
fn draw_next(
    ui: &mut Ui<'_>,
    area: Rect,
    details: &Details,
    looked: &Looked,
    then: Option<&Then<'_>>,
    (key, hint): (&str, &str),
) {
    let theme = ui.theme();
    let has_the_keys = details.pane == Pane::Text;
    let mut row = area.row(area.height.saturating_sub(1));
    row.take_left(2);
    row.take_right(
        2 + if hint.is_empty() {
            0
        } else {
            columns(hint) + 3
        },
    );
    let next = details.next_reason(looked);
    // The last one can still be read.
    let then = then.filter(|_| details.signals(looked).1 == 0);
    if matches!(row.width, ..12) || (next.is_none() && then.is_none()) {
        return;
    }
    ui.fill(row, Hue::Ground);
    let whole = row;
    row.take_left(1);
    row.take_right(1);
    if let Some((_, item)) = next {
        ui.hits.push((whole, Does::NextReason));
        if has_the_keys && !key.is_empty() {
            ui.put_next(&mut row, key, theme.bold(Hue::Yellow));
            row.take_left(1);
        }
        ui.put_next(&mut row, "next", theme.fg(Hue::Dim));
        row.take_left(1);
        ui.put_next(&mut row, "●", theme.fg(Hue::Yellow));
        row.take_left(1);
        ui.put_next(&mut row, &item.text, theme.bold(Hue::Text));
        let about = item.about.as_deref().unwrap_or(&item.beside);
        if !about.is_empty() {
            row.take_left(2);
            let room = usize::from(row.width);
            let fitted = item.signal().and_then(|signal| fit_about(signal, room));
            let about = fitted.unwrap_or_else(|| fit(about, room));
            ui.put_next(&mut row, &about, theme.fg(Hue::Text));
        }
    } else if let Some(then) = then {
        ui.put_next(&mut row, "all looked at", theme.fg(Hue::Dim));
        if then.fits(row.width.saturating_sub(2)) {
            row.take_left(2);
            then.keys(ui, &mut row);
        }
    }
    // The line of the frame goes on after it.
    let end = row.x + 1;
    if let Some((area, _)) = { ui.hits.last_mut() }.filter(|(_, does)| *does == Does::NextReason) {
        area.width = end - whole.x;
    }
    let rest = usize::from(whole.right() - end);
    let border = pane_border(theme, has_the_keys, Hue::Blue);
    ui.canvas
        .put(end, whole.y, &THIN.horizontal.repeat(rest), border);
}

/// The line of an item in `row`.
fn item_line(ui: &mut Ui<'_>, mut row: Rect, item: &Item, chosen: bool) {
    let (theme, motion) = (ui.theme(), ui.look.motion);
    let mut style = match item.reason {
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
    row.take_left(2);
    ui.put(row, &item.beside, dim);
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

/// Draws the text of the chosen item. Returns what is said at the right end of its lower edge.
fn draw_text(
    ui: &mut Ui<'_>,
    area: Rect,
    details: &mut Details,
    now: Now<'_>,
    mut selection: Option<&mut Selection>,
) -> String {
    let theme = ui.theme();
    // Between the borders and an empty column at each side.
    details.lay_out_history(area.inset().inset().width.into(), now);
    let border = pane_border(theme, details.pane == Pane::Text, Hue::Blue);
    ui.hits.push((area, Does::Pane(Pane::Text)));
    let Some(item) = details.current() else {
        ui.canvas.frame(area, &THIN, border);
        return String::new();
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
        return String::new();
    }
    let most = usize::from(inside.height / 2);
    let rows = wrap_between_words(&details.note(now.at), room.width.into(), most);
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
        return String::new();
    }
    let search = details.search.clone();
    let issue = details.issue();
    let still = still_in(&mut selection, Place::Text);
    let (pager, span) = match (still, details.pager()) {
        (Some(still), _) => still,
        (None, Some(pager)) => (pager, None),
        (None, None) => return String::new(),
    };
    let text = inside.inset();
    ui.hits.push((text, Does::Text(Place::Text)));
    let marks = (search.as_deref(), span);
    let hint = pager_rows(ui, inside, pager, marks);
    if let Some(issue) = issue {
        link_lines(ui, text, pager, &issue);
    }
    ui.hint(area, &hint);
    hint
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
    // It is less than the width of the area.
    x += u16::try_from(row.indent).unwrap_or(0);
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
mod tests;
