//! Drawing the whole screen: the first row, the board or the list, the box under
//! the board, and the last rows.

use std::time::{Duration, SystemTime};

use nook_core::event::CheckOutcome;
use nook_core::status::UnfinishedState;
use nook_core::subscription::TaskOverview;
use nook_core::task::TaskId;
use ratatui::Frame;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use crate::action::Action;
use crate::app::{App, Board, Bottom, Group, Hits, Layout, LeaveKey, Link};
use crate::canvas::{Canvas, THIN};
use crate::card::{self, CARD_HEIGHT, age, fit_reason, hue_of, mark, reason, text_styles, title};
use crate::details::{fit_about, kind_of, was_looked_at};
use crate::motion::{Mark, Motion};
use crate::number::{NumberHits, Numbered, link, link_in_reason};
use crate::parts::{Button, ButtonHits, Look, buttons, columns, foot, message, row_ground, titled};
use crate::projects::{DOCK_WIDTH, LIST_WIDTH};
use crate::reader::Results;
use crate::text::{fit, width, wrap};
use crate::theme::{BEHIND_A_TASK, BESIDE_THE_LIST, Hue};
use crate::{
    closed, dialog, form_view, help_view, menu, number, project_form_view, projects_view, talk,
    talk_view, usage,
};

/// How tall the box under the board is, with its border.
const BOX_HEIGHT: u16 = 6;

/// How wide the folded column of the queued tasks is.
const FOLDED_WIDTH: u16 = 11;

/// How much of the width each column takes, in percent. The last one takes the
/// rest.
const SHARES: [u16; 3] = [20, 26, 32];

/// The same for the columns beside the folded one.
const SHARES_BESIDE_FOLDED: [u16; 2] = [29, 45];

/// How wide Ready is at least, if the others can give it the room: then its cards show
/// the steps with a pull request of three digits, and above them whether it can be merged.
const READY_WIDTH: u16 = 33;

/// What Needs you keeps when it gives room to Ready: its cards still show their steps.
const NEEDS_YOU_KEEPS: u16 = 28;

/// What Working keeps, which gives room only after Needs you: `the agent works` still fits.
const WORKING_KEEPS: u16 = 20;

/// The rows above the cards: the first row, an empty one, and the heading with its
/// rule.
const ABOVE_CARDS: u16 = 4;

/// The rows below the body: one for a message, and the last one.
const BELOW_BODY: u16 = 2;

/// The most columns for what a signal in the box is about.
const ABOUT_WIDTH: usize = 34;

/// The fewest columns that the issue leaves to the title in a row of the list.
const TITLE_BESIDE_ISSUE: usize = 8;

/// Draws the screen, and notes where things are for the mouse.
pub(crate) fn draw(app: &mut App, now: SystemTime, frame: &mut Frame<'_>) {
    let area = frame.area();
    app.hits = Hits::default();
    app.set_clock(now);
    app.layout = Layout::for_width(area.width);
    app.projects.is_wide = area.width >= DOCK_WIDTH;
    let board = app.spaces.shown().board();
    let theme = app.theme;
    let mut look = app.look();
    let is_covered = app.details.is_some() || app.closed.is_some();
    // The board behind an open task or list cannot be clicked.
    look.pointer = look.pointer.filter(|_| !is_covered);
    let has_keys = app.list_has_keys();
    let beside = if app.is_docked() { LIST_WIDTH } else { 0 };
    let board_area = Rect {
        x: area.x + beside,
        width: area.width.saturating_sub(beside),
        ..area
    };
    let mut canvas = Canvas::new(frame.buffer_mut());
    canvas.fill(area, theme.ground(Hue::Ground));
    let heading = head(app, &board, &mut canvas, area, look);
    let field_is_open = matches!(app.bottom, Bottom::Find(_) | Bottom::Command(_));
    if !field_is_open {
        // In an open field, their keys would be letters.
        app.hits.buttons.extend(heading.buttons);
    }
    if !has_keys {
        app.hits.projects.opens.extend(heading.opens);
    }
    if board.is_empty() {
        empty(app, &mut canvas, board_area, look);
    } else {
        match app.layout {
            Layout::Columns => board_of(app, &board, now, &mut canvas, board_area, look),
            Layout::List => list(app, &board, now, &mut canvas, board_area, look),
        }
    }
    // Without a project, nothing is on the board that could step back.
    if has_keys && !app.spaces.is_empty() {
        let behind = Rect {
            y: area.y + 1,
            height: area.height.saturating_sub(2),
            ..board_area
        };
        canvas.within(behind).fade(theme, BESIDE_THE_LIST);
    }
    let shows_list = app.shows_the_list();
    if shows_list {
        projects_view::draw(app, &mut canvas, area, look);
    }
    let mut last = Rect {
        y: area.bottom().saturating_sub(1),
        height: area.height.min(1),
        ..area
    };
    if is_covered || !field_is_open {
        foot_of(app, &board, &mut canvas, look, last);
    }
    let mut in_the_terminal = None;
    if is_covered {
        app.hits.buttons.clear();
        app.hits.numbers.clear();
        canvas.fade(theme, BEHIND_A_TASK);
        if app.details.is_none() {
            if let Some(inside) = closed::draw(app, now, &mut canvas, area) {
                last = inside;
            }
        } else if app.talk.is_some() {
            if let Some(drawn) = talk_view::draw(app, now, &mut canvas, area) {
                (last, in_the_terminal) = (drawn.last, drawn.cursor);
            }
        } else if let Some(inside) = dialog::draw(app, now, &mut canvas, area) {
            last = inside;
        }
    }
    // What is said about the board does not cover the list that stands beside it.
    let said = if shows_list && !is_covered {
        LIST_WIDTH
    } else {
        0
    };
    let beside_the_list = Rect {
        x: area.x + said,
        width: area.width.saturating_sub(said),
        ..area
    };
    notice(app, &mut canvas, beside_the_list);
    if app.is_covered() {
        app.hits.buttons.clear();
        app.hits.numbers.clear();
        in_the_terminal = None;
    }
    let in_a_dialog = dialogs(app, &mut canvas, area);
    let cursor = bottom(app, &mut canvas, last, said)
        .or(in_a_dialog)
        .or(in_the_terminal);
    app.turns_in = turns_in(&board, &canvas, look.motion);
    canvas.fit(theme);
    if let Some((x, y)) = cursor {
        frame.set_cursor_position((x, y));
    }
}

/// Draws the dialogs that are over everything else. Returns where the cursor belongs, if
/// one of them has a field with the keys.
fn dialogs(app: &mut App, canvas: &mut Canvas<'_>, area: Rect) -> Option<(u16, u16)> {
    let cursor = form_view::draw(app, canvas, area);
    let cursor = cursor.or(project_form_view::draw(app, canvas, area));
    menu::draw(app, canvas, area);
    help_view::draw(app, canvas, area);
    usage::draw(app, canvas, area);
    if app.number.is_none() {
        return cursor;
    }
    // It can be over a dialog that asks before something is done.
    app.hits.buttons.clear();
    app.hits.numbers.clear();
    number::draw(app, canvas, area);
    None
}

/// How long it is until a mark on the screen turns, if one does. A dialog can be over
/// every such mark, and a long list can have them out of view, so what counts is what
/// was drawn.
fn turns_in(board: &Board, canvas: &Canvas<'_>, motion: Motion) -> Option<Duration> {
    let turns = motion.is_on
        && !board.column(Group::Working).is_empty()
        && canvas.shows(motion.symbol(Mark::Runs));
    turns.then(|| motion.next_turn())
}

/// The last row: what can be done now, and at the right the usage of Claude Code, whose
/// place does not depend on the buttons.
fn foot_of(app: &mut App, board: &Board, canvas: &mut Canvas<'_>, look: Look, last: Rect) {
    let all = if app.list_has_keys() {
        projects_view::buttons(app)
    } else {
        buttons_of(app, board)
    };
    canvas.fill(last, look.theme.ground(Hue::Panel));
    let usage = usage::on_the_board(app, canvas, look, last);
    let row = Rect {
        width: usage.map_or(last.width, |usage| usage.x - last.x - 1),
        ..last
    };
    foot(canvas, look, row, &all, "", &mut app.hits.buttons);
    let usage = usage.map(|area| (area, KeyCode::Char('u').into()));
    app.hits.buttons.extend(usage);
}

/// What the first row has that can be clicked.
struct HeadHits {
    /// The button of the help, and where it says how many tasks are closed, which
    /// opens their list.
    buttons: ButtonHits,
    /// What opens the list of projects: the name of the project, and what is said
    /// about the others.
    opens: Vec<Rect>,
}

/// What a number of the first row is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Count {
    /// The tasks that need the user, which have a background if there are some.
    NeedYou(bool),
    /// The tasks that need the user in the other projects.
    Elsewhere,
    Closed,
    Other,
}

/// The numbers of the first row, with the most important one first.
fn counts(app: &App, board: &Board) -> Vec<(String, Style, Count)> {
    let theme = app.theme;
    let dim = theme.fg(Hue::Dim);
    let has_projects = !app.spaces.is_empty();
    let need = board.column(Group::NeedsYou).len();
    let running = board.running;
    let queued = board.column(Group::Queued).len();
    let max = app
        .spaces
        .shown()
        .live
        .slots()
        .and_then(|slots| slots.max_parallel);
    let elsewhere = app.elsewhere();
    let mut parts: Vec<(String, Style, Count)> = Vec::new();
    if !has_projects {
        // There is nothing to count.
    } else if need > 0 {
        let filled = theme.filled(Hue::Yellow).add_modifier(Modifier::BOLD);
        parts.push((format!("{need} need you"), filled, Count::NeedYou(true)));
    } else if elsewhere.waiting > 0 {
        parts.push(("0 need you".to_owned(), dim, Count::NeedYou(false)));
    } else {
        parts.push(("nothing needs you".to_owned(), dim, Count::NeedYou(false)));
    }
    if has_projects && !app.shows_the_list() && elsewhere.waiting > 0 {
        let mark = if elsewhere.is_marked { "●" } else { "" };
        let text = format!("{mark}+{} elsewhere", elsewhere.waiting);
        parts.push((text, theme.bold(Hue::Yellow), Count::Elsewhere));
    }
    if has_projects {
        let running = match max {
            Some(max) => format!("{running}/{max} running"),
            None => format!("{running} running"),
        };
        parts.push((running, dim, Count::Other));
    }
    if queued > 0 {
        parts.push((format!("{queued} queued"), dim, Count::Other));
    }
    if board.closed > 0 {
        parts.push((format!("{} closed", board.closed), dim, Count::Closed));
    }
    parts
}

/// The first row.
fn head(app: &App, board: &Board, canvas: &mut Canvas<'_>, area: Rect, look: Look) -> HeadHits {
    let theme = look.theme;
    let has_projects = !app.spaces.is_empty();
    let mut parts = counts(app, board);
    let whole = usize::from(area.width);
    let label_start = width(" nook ");
    // Drop the counts from the right until the name of the project has some room.
    while !parts.is_empty() && whole < label_start + 4 + counts_width(&parts) + 1 {
        parts.pop();
    }
    let counts = counts_width(&parts);
    let label_room = whole.saturating_sub(label_start + counts + usize::from(counts > 0) * 2 + 1);
    // The name of the project keeps some room.
    let help_room = usize::from(columns(" ? help ")) + 1;
    let has_help = label_room >= help_room + 4;
    let label_room = label_room - if has_help { help_room } else { 0 };
    let row = Rect {
        height: area.height.min(1),
        ..area
    };
    canvas.fill(row, theme.ground(Hue::Panel));
    canvas.put(area.x + 1, area.y, "nook", theme.bold(Hue::Mauve));
    let label_at = area.x + u16::try_from(label_start).unwrap_or(0);
    let label = fit(&app.spaces.shown().label, label_room);
    let used = canvas.put(label_at, area.y, &label, theme.bold(Hue::Text));
    let mut hits = HeadHits {
        buttons: Vec::new(),
        opens: Vec::new(),
    };
    if has_help {
        let x = label_at + used + u16::from(used > 0);
        let width = row.right().saturating_sub(x);
        let place = Rect { x, width, ..row };
        let help = [Button::new(KeyCode::Char('?'), "?", "help")];
        buttons(canvas, look, place, &help, &mut hits.buttons);
    }
    if has_projects {
        hits.opens.push(Rect {
            x: label_at,
            width: used,
            ..row
        });
    }
    let mut x = u16::try_from(whole.saturating_sub(counts + 1)).unwrap_or(0);
    for (index, (text, style, count)) in parts.iter().enumerate() {
        if index > 0 {
            x += 2;
        }
        let at = area.x + x;
        if *count == Count::NeedYou(true) && x > 0 {
            canvas.put(at - 1, area.y, " ", *style);
            canvas.put(at + columns(text), area.y, " ", *style);
        }
        let width = canvas.put(at, area.y, text, *style);
        let area = Rect {
            x: at,
            width,
            ..row
        };
        match count {
            Count::Closed => hits.buttons.push((area, KeyCode::Char('v').into())),
            Count::Elsewhere => hits.opens.push(area),
            Count::NeedYou(_) | Count::Other => {}
        }
        x += width;
    }
    hits
}

fn counts_width(parts: &[(String, Style, Count)]) -> usize {
    let widths = parts.iter().map(|(text, ..)| width(text));
    widths.sum::<usize>() + 2 * parts.len().saturating_sub(1)
}

/// What is wrong with the connection, if something is.
fn has_notice(app: &App) -> bool {
    matches!(app.spaces.shown().link, Link::Lost(_) | Link::OtherVersion)
}

/// Says in the second row that the tasks may be out of date, also behind an open
/// task.
fn notice(app: &App, canvas: &mut Canvas<'_>, area: Rect) {
    let notice = match &app.spaces.shown().link {
        Link::Connecting | Link::Live => return,
        Link::Lost(reason) => {
            format!("Connection lost: {reason}. Tasks may be out of date.")
        }
        Link::OtherVersion => "nook was updated and the daemon runs another version. \
                               Open nook again. The tasks may be out of date."
            .to_owned(),
    };
    let row = Rect {
        y: area.y + 1,
        height: 1,
        ..area
    };
    canvas.fill(row, app.theme.ground(Hue::Ground));
    let room = usize::from(area.width).saturating_sub(1);
    let style = app.theme.bold(Hue::Red);
    canvas.put(area.x + 1, row.y, &fit(&notice, room), style);
}

/// One line in the middle of a board without a task.
fn empty(app: &mut App, canvas: &mut Canvas<'_>, area: Rect, look: Look) {
    let text = match app.spaces.shown().link {
        _ if app.spaces.is_empty() => "No projects yet. n adds one.",
        Link::Connecting => "Connecting to the nook daemon…",
        Link::Live => "No open tasks.",
        Link::Lost(_) | Link::OtherVersion => return,
    };
    let text = fit(text, usize::from(area.width).saturating_sub(2));
    let x = area.x + (area.width - columns(&text)) / 2;
    let y = area.y + area.height / 2;
    canvas.put(x, y, &text, app.theme.bold(Hue::Text));
    if app.spaces.shown().link == Link::Live && !app.spaces.is_empty() {
        let button = [Button::new(KeyCode::Char('n'), "n", "new task")];
        let width = columns(" n new task ").min(area.width);
        let row = Rect {
            x: area.x + (area.width - width) / 2,
            y: y + 2,
            width,
            height: 1,
        };
        if row.y + 2 < area.bottom() {
            buttons(canvas, look, row, &button, &mut app.hits.buttons);
        }
    }
}

/// The widths of the four columns. An empty column of queued tasks folds. Nothing else
/// that is in the columns counts, so that they do not jump when a task moves.
fn column_widths(total: u16, folded: bool) -> [u16; 4] {
    let share = |of: u16, percent: u16| {
        let share = u32::from(of) * u32::from(percent) / 100;
        u16::try_from(share).unwrap_or(of)
    };
    let [queued, mut working, mut needs_you] = if folded {
        let rest = total.saturating_sub(FOLDED_WIDTH);
        let [working, needs_you] = SHARES_BESIDE_FOLDED.map(|percent| share(rest, percent));
        [FOLDED_WIDTH, working, needs_you]
    } else {
        SHARES.map(|percent| share(total, percent))
    };
    let mut ready = total.saturating_sub(queued + working + needs_you);
    for (column, keeps) in [
        (&mut needs_you, NEEDS_YOU_KEEPS),
        (&mut working, WORKING_KEEPS),
    ] {
        let missing = READY_WIDTH.saturating_sub(ready);
        let given = missing.min(column.saturating_sub(keeps));
        *column -= given;
        ready += given;
    }
    [queued, working, needs_you, ready]
}

fn board_of(
    app: &mut App,
    board: &Board,
    now: SystemTime,
    canvas: &mut Canvas<'_>,
    area: Rect,
    look: Look,
) {
    let folded = board.column(Group::Queued).is_empty();
    let widths = column_widths(area.width, folded);
    let body = area.bottom().saturating_sub(BELOW_BODY);
    let has_box = area.height >= ABOVE_CARDS + CARD_HEIGHT + BOX_HEIGHT + BELOW_BODY;
    let cards_end = if has_box { body - BOX_HEIGHT } else { body };
    let mut x = area.x;
    for (group, width) in Group::COLUMNS.into_iter().zip(widths) {
        let y = area.y + 2;
        let column = Rect {
            x,
            y,
            width,
            height: cards_end.saturating_sub(y),
        };
        draw_column(app, board, group, now, canvas, column, look);
        x = x.saturating_add(width);
    }
    if has_box && let Some(overview) = app.spaces.shown().selected_task() {
        let area = Rect {
            y: cards_end,
            height: BOX_HEIGHT,
            ..area
        };
        let numbers = box_below(app, overview, canvas, area);
        app.hits.numbers.extend(numbers);
    }
}

fn draw_column(
    app: &mut App,
    board: &Board,
    group: Group,
    now: SystemTime,
    canvas: &mut Canvas<'_>,
    column: Rect,
    look: Look,
) {
    let theme = look.theme;
    let ids = board.column(group);
    let mut canvas = canvas.within(column);
    app.hits.columns.push((column, group));

    let area = Rect {
        y: column.y + 2,
        width: column.width.saturating_sub(1),
        height: column.height.saturating_sub(2),
        ..column
    };
    let total = ids.len();
    // Each card has an empty row after it, which the last one does not need.
    let slot = usize::from(CARD_HEIGHT + 1);
    let room = usize::from(area.height);
    let visible = if total * slot <= room + 1 {
        total
    } else {
        (room / slot).max(1)
    };
    let has_keys = app.list_has_keys();
    let space = app.spaces.shown_mut();
    let at = space
        .selected
        .and_then(|id| ids.iter().position(|&other| other == id));
    let scroll = &mut space.scroll[group.column()];
    let mut first = (*scroll).min(total.saturating_sub(visible));
    if let Some(at) = at {
        if at < first {
            first = at;
        } else if at >= first + visible {
            first = at + 1 - visible;
        }
    }
    *scroll = first;

    let heading = theme.bold(group.hue());
    let rule_width = column.width.saturating_sub(3);
    let count = ids.len().to_string();
    let title = fit(group.title(), usize::from(rule_width));
    let used = canvas.put(column.x + 1, column.y, &title, heading);
    if rule_width > used + columns(&count) {
        let x = column.x + 1 + rule_width - columns(&count);
        canvas.put(x, column.y, &count, heading);
    }
    let above = format!("↑{first}");
    if first > 0 && rule_width > used + columns(&above) + columns(&count) + 1 {
        let dim = theme.fg(Hue::Dim);
        canvas.put(column.x + 2 + used, column.y, &above, dim);
    }
    let rule = if group == Group::NeedsYou {
        "━"
    } else {
        "─"
    };
    let style = theme.fg(group.hue());
    canvas.repeat(column.x + 1, column.y + 1, rule, rule_width, style);

    let mut canvas = canvas.within(area);
    let mut y = area.y;
    for &id in ids.iter().skip(first).take(visible) {
        let Some(overview) = app.spaces.shown().live.task(id) else {
            continue;
        };
        let card_area = Rect {
            y,
            height: CARD_HEIGHT,
            ..area
        };
        let chosen = app.spaces.shown().selected == Some(id) && !has_keys;
        let numbers = card::draw(&mut canvas, card_area, overview, chosen, now, look);
        app.hits.numbers.extend(numbers);
        app.hits.cards.push((card_area.intersection(area), id));
        y += CARD_HEIGHT + 1;
    }
    let below = total - first - visible;
    if below > 0 {
        let more = format!("↓ {below} more");
        canvas.put(area.x + 2, y - 1, &more, theme.fg(Hue::Dim));
    }
}

/// The box under the board with more of the chosen task. Returns the numbers in it that
/// can be clicked.
fn box_below(
    app: &App,
    overview: &TaskOverview,
    canvas: &mut Canvas<'_>,
    area: Rect,
) -> NumberHits {
    let mut numbers = NumberHits::new();
    let look = app.look();
    let theme = app.theme;
    let hue = hue_of(overview);
    let mut canvas = canvas.within(area);
    canvas.fill(area, theme.ground(Hue::Panel));
    let room = usize::from(area.width).saturating_sub(6);
    let heading = fit(&format!("{} {}", overview.task.id, title(overview)), room);
    let heading = (&*heading, theme.bold(hue));
    titled(&mut canvas, area, &THIN, theme.fg(hue), heading);
    let inner = Rect {
        x: area.x + 2,
        y: area.y + 1,
        width: area.width.saturating_sub(5),
        height: area.height - 2,
    };
    let room = usize::from(inner.width);
    let results = app.glance();
    let has_signals = results.is_some_and(|results| !results.details.signals.is_empty());
    match results {
        Some(results) if has_signals => signals(app, results, &mut canvas, inner),
        _ => {
            let [_, style] = text_styles(theme, overview, false);
            for (line, y) in wrap(&reason(overview, app.clock), room, 2)
                .iter()
                .zip(inner.y..)
            {
                canvas.put(inner.x, y, line, style);
                let line = (inner.x, y, line.as_str());
                link_in_reason(&mut canvas, look, line, overview, &mut numbers);
            }
        }
    }
    let row = Rect {
        y: inner.y + 2,
        height: 1,
        ..inner
    };
    gates(overview, results, look, &mut canvas, row);
    let asked = overview.prompt.as_deref().unwrap_or("not recorded");
    let dim = theme.fg(Hue::Dim);
    let issue = overview.issue.as_ref();
    let issue = issue.map_or(String::new(), |issue| format!("issue #{}  ", issue.number));
    let used = canvas.put(inner.x, inner.y + 3, &issue, theme.fg(Hue::Blue));
    if let Some(number) = Numbered::issue_of(overview) {
        let issue = (inner.x, inner.y + 3, issue.as_str());
        link(&mut canvas, look, issue, &number, &mut numbers);
    }
    let room = room.saturating_sub(usize::from(used));
    canvas.put(inner.x + used, inner.y + 3, &fit(asked, room), dim);
    numbers
}

/// The signals in two rows, with `…` at the end if there are more.
fn signals(app: &App, results: &Results, canvas: &mut Canvas<'_>, area: Rect) {
    let theme = app.theme;
    let dim = theme.fg(Hue::Dim);
    let end = area.right().saturating_sub(2);
    let (mut x, mut y) = (area.x, area.y);
    for signal in &results.details.signals {
        let kind = kind_of(signal);
        let about = fit_about(signal, ABOUT_WIDTH).unwrap_or_default();
        let wanted = 2 + columns(&kind) + u16::from(!about.is_empty()) + columns(&about);
        if x > area.x && x + wanted > end {
            (x, y) = (area.x, y + 1);
        }
        if y > area.y + 1 {
            canvas.put(end + 1, area.y + 1, "…", dim);
            return;
        }
        let (mark, hue) = if was_looked_at(&results.details, signal, &app.spaces.shown().looked) {
            ("○", Hue::Dim)
        } else {
            ("●", Hue::Yellow)
        };
        canvas.put(x, y, mark, theme.fg(hue));
        let used = canvas.put(x + 2, y, &kind, theme.bold(Hue::Text));
        canvas.put(x + 3 + used, y, &about, dim);
        x += wanted + 3;
    }
}

/// A gate in the box under the board.
struct Gate<'a> {
    mark: &'static str,
    name: &'a str,
    /// What is said after the name, which is never cut before it.
    more: String,
    hue: Hue,
    place: Place,
}

/// Which gates leave the box first if there is no room for all of them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Passed,
    NotRun,
    /// It failed, runs, or waits for another task.
    Matters,
}

/// The gates of the last run in the order they run. `results` can still be those from
/// before the gate of `overview` began.
fn gates_of<'a>(overview: &'a TaskOverview, results: &'a Results, motion: Motion) -> Vec<Gate<'a>> {
    let details = &results.details;
    let run = details.checked_run();
    let ended = { details.checks.iter() }
        .filter(|check| check.run == run)
        .map(|check| {
            let (mark, hue, place) = match check.result.outcome {
                CheckOutcome::Passed => ("✓", Hue::Green, Place::Passed),
                CheckOutcome::Failed | CheckOutcome::TimedOut => ("✗", Hue::Red, Place::Matters),
            };
            Gate {
                mark,
                name: &check.result.name,
                more: String::new(),
                hue,
                place,
            }
        });
    let runs = overview.running_check.as_ref().map(|check| {
        let known = results.running_gate.as_ref();
        let known = known.filter(|gate| gate.name == check.name);
        let time = known.map(|gate| format!(" {}", motion.running_for(gate.since)));
        Gate {
            mark: motion.symbol(Mark::Runs),
            name: &check.name,
            more: time.unwrap_or_default(),
            hue: Hue::Cyan,
            place: Place::Matters,
        }
    });
    let waits = overview.task.waiting_check.as_ref().map(|check| Gate {
        mark: "·",
        name: &check.name,
        more: " waits".to_owned(),
        hue: Hue::Dim,
        place: Place::Matters,
    });
    let current = runs.or(waits);
    let unfinished: Vec<_> = { details.unfinished_checks.iter() }
        .filter(|check| check.run == run)
        .collect();
    // Those up to the current one have their turn already.
    let begun = current.as_ref().and_then(|current| {
        let at = unfinished.iter().position(|is| is.name == current.name);
        at.map(|at| at + 1)
    });
    let not_run = unfinished.into_iter().skip(begun.unwrap_or(0));
    let not_run = not_run.filter_map(|check| {
        let (mark, more) = match check.state {
            UnfinishedState::ToCome => ("·", ""),
            UnfinishedState::DidNotRun => ("-", " did not run"),
            UnfinishedState::Running | UnfinishedState::Stopped | UnfinishedState::Waiting => {
                return None;
            }
        };
        Some(Gate {
            mark,
            name: &check.name,
            more: more.to_owned(),
            hue: Hue::Dim,
            place: Place::NotRun,
        })
    });
    ended.chain(current).chain(not_run).collect()
}

/// The gates of the last run, and at the right how much the task changed. If there
/// is no room for all gates, those that passed are counted, and then those that did not
/// run.
fn gates(
    overview: &TaskOverview,
    results: Option<&Results>,
    look: Look,
    canvas: &mut Canvas<'_>,
    row: Rect,
) {
    let Some(results) = results else { return };
    let (theme, motion) = (look.theme, look.motion);
    let details = &results.details;
    let dim = theme.fg(Hue::Dim);
    let count = |count: usize, name: &str| {
        let plural = if count == 1 { "" } else { "s" };
        format!("{count} {name}{plural}")
    };
    let changed = match (&details.diff, &results.commits) {
        (None, _) => "no changes yet".to_owned(),
        (Some(diff), Ok(commits)) => format!(
            "{}, {}",
            count(commits.len(), "commit"),
            count(diff.files.len(), "file")
        ),
        (Some(diff), Err(_)) => count(diff.files.len(), "file"),
    };
    let at = row.right().saturating_sub(columns(&changed));
    canvas.put(at, row.y, &changed, dim);

    let mut all = gates_of(overview, results, motion);
    let room = usize::from(at.saturating_sub(row.x + 2));
    let mut x = row.x + canvas.put(row.x, row.y, "gates", dim) + 2;
    if all.is_empty() {
        let text = fit("none has run", room.saturating_sub(7));
        canvas.put(x, row.y, &text, dim);
        return;
    }
    let total = all.len();
    let room_for_more = |shown: usize| if shown < total { 8 } else { 0 };
    let wanted = |gates: &[Gate<'_>]| -> usize {
        let names = gates
            .iter()
            .map(|gate| width(gate.name) + width(&gate.more) + 4);
        7 + names.sum::<usize>() + room_for_more(gates.len())
    };
    while wanted(&all) > room + 2 && all.len() > 1 {
        let first = all.iter().map(|gate| gate.place).min();
        let last = all.iter().rposition(|gate| Some(gate.place) == first);
        all.remove(last.unwrap_or(0));
    }
    for gate in &all {
        let left = usize::from(at.saturating_sub(x + 4));
        let left = left.saturating_sub(room_for_more(all.len()));
        // A long name leaves the room to what is said after it.
        let name = fit(gate.name, left.saturating_sub(width(&gate.more)));
        let text = fit(&format!("{name}{}", gate.more), left);
        let text = format!("{} {text}", gate.mark);
        x += canvas.put(x, row.y, &text, theme.fg(gate.hue)) + 2;
    }
    if all.len() < total {
        canvas.put(x, row.y, &format!("+{} more", total - all.len()), dim);
    }
}

/// A row of the list.
enum Row {
    Heading(Group, usize),
    Task(TaskId),
}

fn list(
    app: &mut App,
    board: &Board,
    now: SystemTime,
    canvas: &mut Canvas<'_>,
    area: Rect,
    look: Look,
) {
    let theme = look.theme;
    let has_keys = app.list_has_keys();
    let above = 1 + u16::from(has_notice(app));
    let body = Rect {
        y: area.y + above,
        height: area.height.saturating_sub(above + BELOW_BODY),
        ..area
    };
    let mut rows = Vec::new();
    for group in Group::LIST {
        let ids = board.column(group);
        if !ids.is_empty() {
            rows.push(Row::Heading(group, ids.len()));
            rows.extend(ids.iter().map(|&id| Row::Task(id)));
        }
    }
    let total = rows.len();
    let height = usize::from(body.height);
    let visible = if total <= height {
        total
    } else {
        height.saturating_sub(1)
    };
    let at = rows
        .iter()
        .position(|row| matches!(row, Row::Task(id) if app.spaces.shown().selected == Some(*id)));
    let mut first = app
        .spaces
        .shown()
        .list_scroll
        .min(total.saturating_sub(visible));
    if let Some(at) = at {
        if at < first {
            first = at;
        } else if at >= first + visible {
            first = at + 1 - visible;
        }
        // The heading of the group goes with its first task.
        if first > 0 && at == first && matches!(rows[first - 1], Row::Heading(..)) {
            first -= 1;
        }
    }
    app.spaces.shown_mut().list_scroll = first;
    app.hits.list = Some(body);

    let widths = {
        let tasks = || app.spaces.shown().live.tasks();
        let ids = tasks().map(|overview| overview.task.id.to_string().len());
        let ages = tasks().map(|overview| width(&age(overview.state_since, now)));
        (ids.max().unwrap_or(1), ages.max().unwrap_or(2))
    };
    let dim = theme.fg(Hue::Dim);
    let mut canvas = canvas.within(body);
    for (row, y) in rows.iter().skip(first).take(visible).zip(body.y..) {
        match row {
            Row::Heading(group, count) => {
                let title = fit(group.title(), usize::from(body.width).saturating_sub(1));
                let used = canvas.put(body.x + 1, y, &title, theme.bold(group.hue()));
                canvas.put(body.x + 2 + used, y, &count.to_string(), dim);
            }
            Row::Task(id) => {
                let Some(overview) = app.spaces.shown().live.task(*id) else {
                    continue;
                };
                let chosen = app.spaces.shown().selected == Some(*id) && !has_keys;
                let row = Rect {
                    y,
                    height: 1,
                    ..body
                };
                let numbers = task_row(&mut canvas, row, overview, chosen, widths, now, look);
                app.hits.numbers.extend(numbers);
                app.hits.cards.push((row, *id));
            }
        }
    }
    if visible < total {
        let tasks = |rows: &[Row]| {
            let tasks = rows.iter().filter(|row| matches!(row, Row::Task(_)));
            tasks.count()
        };
        let (above, below) = (tasks(&rows[..first]), tasks(&rows[first + visible..]));
        let y = body.y + u16::try_from(visible).unwrap_or(0);
        let more = fit(&more(above, below), usize::from(body.width));
        canvas.put(body.x + 1, y, &more, dim);
    }
}

/// `↑ 2  ↓ 3 more`
pub(crate) fn more(above: usize, below: usize) -> String {
    let mut parts = Vec::new();
    if above > 0 {
        parts.push(format!("↑ {above}"));
    }
    if below > 0 {
        parts.push(format!("↓ {below}"));
    }
    format!("{} more", parts.join("  "))
}

/// A task in the list. Returns the numbers in its row that can be clicked.
fn task_row(
    canvas: &mut Canvas<'_>,
    area: Rect,
    overview: &TaskOverview,
    chosen: bool,
    (id_width, age_width): (usize, usize),
    now: SystemTime,
    look: Look,
) -> NumberHits {
    let mut numbers = NumberHits::new();
    let theme = look.theme;
    let hue = hue_of(overview);
    let dim = theme.fg(Hue::Dim);
    let whole = usize::from(area.width);
    let (x, y) = (area.x, area.y);
    let cell = |at: usize| x + u16::try_from(at).unwrap_or(0);
    row_ground(canvas, look, area, chosen);
    if chosen {
        canvas.put(x + 1, y, "▌", theme.fg(hue));
    }
    let mark = look.motion.symbol(mark(overview));
    canvas.put(x + 2, y, mark, theme.bold(hue));
    let id = format!("{:>id_width$}", overview.task.id);
    canvas.put(x + 4, y, &id, dim);

    let start = 5 + id_width.max(3);
    let rest = whole.saturating_sub(start);
    let end = if rest >= age_width + 6 {
        whole - age_width - 1
    } else {
        whole
    };
    let room = end.saturating_sub(start);
    let title_width = if room >= 30 {
        (whole * 52 / 100).saturating_sub(start)
    } else {
        room
    };
    let issue = overview.issue.as_ref();
    let issue = issue.map_or(String::new(), |issue| format!("#{}", issue.number));
    // The issue takes its room from the title of its row alone, so that the others
    // stay where they are. A line separates the two numbers, as on a card.
    let title_at = 4 + id_width + 3 + width(&issue) + 1;
    let title_at = if !issue.is_empty() && title_at + TITLE_BESIDE_ISSUE <= start + title_width {
        canvas.put(cell(4 + id_width + 1), y, "─", theme.fg(Hue::Line));
        let at = cell(4 + id_width + 3);
        canvas.put(at, y, &issue, dim);
        if let Some(number) = Numbered::issue_of(overview) {
            link(canvas, look, (at, y, &issue), &number, &mut numbers);
        }
        title_at
    } else {
        start
    };
    let [title_style, reason_style] = text_styles(theme, overview, chosen);
    let text = fit(title(overview), start + title_width - title_at);
    canvas.put(cell(title_at), y, &text, title_style);
    let reason_at = start + title_width + 1;
    if reason_at < end {
        let text = fit_reason(overview, now, end - 1 - reason_at, true);
        canvas.put(cell(reason_at), y, &text, reason_style);
        let reason = (cell(reason_at), y, text.as_str());
        link_in_reason(canvas, look, reason, overview, &mut numbers);
    }
    if end < whole {
        let age = format!("{:>age_width$}", age(overview.state_since, now));
        canvas.put(cell(end), y, &age, dim);
    }
    numbers
}

/// What can be done on the board.
fn buttons_of(app: &App, board: &Board) -> Vec<Button> {
    let mut all = vec![Button::new(KeyCode::Char(' '), "space", "keys")];
    if !board.is_empty() {
        all.push(Button::new(KeyCode::Enter, "enter", "open"));
    }
    if let Some(overview) = app.spaces.shown().selected_task() {
        let actions = Action::offered(overview);
        all.extend(talk::buttons_with(talk::button(overview), &actions));
    }
    all.push(if app.search.is_some() {
        Button::new(KeyCode::Char('n'), "n", "next match")
    } else {
        Button::new(KeyCode::Char('n'), "n", "new")
    });
    if !board.is_empty() {
        all.push(Button::new(KeyCode::Char('o'), "o", "task"));
    }
    all
}

/// Draws what is said above the `last` row, from `left` cells in, or the field in
/// it. Returns where the cursor belongs, if a field is open.
fn bottom(app: &mut App, canvas: &mut Canvas<'_>, last: Rect, left: u16) -> Option<(u16, u16)> {
    let theme = app.theme;
    // What goes away on its own is not where what stays is.
    let at_the_right = matches!(app.bottom, Bottom::Done { .. });
    let mut say = |text: &str, hue| {
        if last.y > 0 {
            let row = Rect {
                x: last.x + left,
                y: last.y - 1,
                width: last.width.saturating_sub(left),
                ..last
            };
            message(canvas, theme, row, (text, hue), at_the_right);
        }
    };
    let (prefix, field) = match &mut app.bottom {
        Bottom::Keys => return None,
        Bottom::Message(text) => {
            say(text, Hue::Green);
            return None;
        }
        Bottom::Done { text, since } => {
            // If the clock was set back, its time begins again.
            *since = Some(since.map_or(app.clock, |since| since.min(app.clock)));
            say(text, Hue::Green);
            return None;
        }
        Bottom::Wrong(text) => {
            say(text, Hue::Red);
            return None;
        }
        Bottom::Leave(key) => {
            let name = match key {
                LeaveKey::Q => "q",
                LeaveKey::CtrlC => "ctrl+c",
            };
            let question = format!("Press {name} again to leave nook. The tasks keep running.");
            say(&question, Hue::Yellow);
            return None;
        }
        Bottom::Find(field) => ("/", field),
        Bottom::Command(field) => (":", field),
    };
    canvas.fill(last, theme.ground(Hue::Surface));
    let start = 1 + canvas.put(last.x + 1, last.y, prefix, theme.bold(Hue::Yellow));
    let row = Rect {
        x: last.x + start,
        width: last.width.saturating_sub(start),
        ..last
    };
    field.draw(canvas, row, &theme)
}

#[cfg(test)]
mod tests {
    use nook_core::config::OnFail;
    use nook_core::event::CheckStarted;
    use nook_core::protocol::{Response, Snapshot};
    use nook_core::pull_request::{PullRequestCheckOutcome, ReviewVerdict};
    use nook_core::status::UnfinishedState;
    use nook_core::subscription::TaskOverview;
    use nook_core::task::TaskState;

    use ratatui::crossterm::event::{Event, KeyCode, KeyModifiers, MouseEvent, MouseEventKind};
    use ratatui::style::{Color, Modifier};

    use super::column_widths;
    use crate::app::{App, Update};
    use crate::details::Pane;
    use crate::fixtures::{
        app, blank_app, checked, conflicting, controls, from_daemon, github, give_results, issue,
        last_gate_waits, named, now, open, ready_pull_requests, render, results,
        second_gate_failed, several_signals, task, text, third_gate_runs, unfinished, verifying,
        with_check, with_review, with_status, without_names,
    };
    use crate::reader::Results;
    use crate::theme::Scheme;

    fn lines(app: &mut App, width: u16, height: u16) -> Vec<String> {
        text(&render(app, width, height))
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn the_head_counts_what_needs_the_user_what_runs_what_waits_and_what_is_closed() {
        let mut app = app(
            Scheme::Plain,
            vec![
                task(1, TaskState::Queued, "waits", 1),
                task(2, TaskState::Running, "started", 1),
                task(3, TaskState::Failed, "failed", 1),
                task(4, TaskState::Error, "error", 1),
                task(5, TaskState::Cleaned, "removed", 1),
                task(6, TaskState::Cleaned, "removed", 1),
            ],
        );

        let head = lines(&mut app, 100, 30).remove(0);

        assert!(
            head.ends_with("2 need you  1/4 running  1 queued  2 closed"),
            "{head:?}"
        );
        assert!(head.starts_with(" nook app"), "{head:?}");
    }

    #[test]
    fn the_head_leaves_out_what_is_zero_but_not_the_running_and_says_4_running_without_a_limit() {
        let mut app = blank_app(Scheme::Plain);
        from_daemon(
            &mut app,
            Update::Message(Response::Snapshot(Snapshot {
                seq: 1,
                tasks: vec![task(1, TaskState::Passed, "ok", 1)],
            })),
        );

        let head = lines(&mut app, 100, 30).remove(0);

        assert!(head.ends_with("0 running"), "{head:?}");
        assert!(!head.contains("need you"), "{head:?}");
        assert!(!head.contains("queued"), "{head:?}");
        assert!(!head.contains("closed"), "{head:?}");

        let mut working = blank_app(Scheme::Plain);
        from_daemon(
            &mut working,
            Update::Message(Response::Snapshot(Snapshot {
                seq: 1,
                tasks: vec![
                    task(1, TaskState::Running, "started", 1),
                    task(2, TaskState::Preparing, "started", 1),
                    task(3, TaskState::Verifying, "started", 1),
                    task(4, TaskState::Running, "started", 1),
                ],
            })),
        );
        let head = lines(&mut working, 100, 30).remove(0);
        assert!(head.ends_with("4 running"), "{head:?}");
    }

    #[test]
    fn a_lost_connection_is_told_with_its_reason_and_that_the_tasks_may_be_out_of_date() {
        let mut app = app(
            Scheme::Plain,
            vec![task(1, TaskState::Running, "started", 1)],
        );
        assert_eq!(lines(&mut app, 100, 30)[1], "");

        from_daemon(
            &mut app,
            Update::Lost("the daemon closed the connection".to_owned()),
        );
        let notice = lines(&mut app, 100, 30).remove(1);

        assert!(notice.contains("Connection lost"), "{notice:?}");
        assert!(
            notice.contains("the daemon closed the connection"),
            "{notice:?}"
        );
        assert!(notice.contains("may be out of date"), "{notice:?}");

        from_daemon(
            &mut app,
            Update::Message(Response::Snapshot(Snapshot {
                seq: 2,
                tasks: vec![task(1, TaskState::Running, "started", 1)],
            })),
        );
        assert_eq!(
            lines(&mut app, 100, 30)[1],
            "",
            "a snapshot ends the notice"
        );
    }

    #[test]
    fn another_version_of_the_daemon_says_that_nook_was_updated_and_has_to_be_opened_again() {
        let mut app = app(Scheme::Plain, vec![]);

        from_daemon(&mut app, Update::OtherVersion);
        let notice = lines(&mut app, 100, 30).remove(1);

        assert!(notice.contains("nook was updated"), "{notice:?}");
        assert!(notice.contains("Open nook again"), "{notice:?}");
    }

    #[test]
    fn before_the_first_snapshot_the_board_says_it_connects_and_not_that_there_is_no_task() {
        let mut app = blank_app(Scheme::Plain);

        let screen = lines(&mut app, 100, 10).join("\n");

        assert!(screen.contains("Connecting"), "{screen}");
        assert!(!screen.contains("No open tasks"), "{screen}");
    }

    #[test]
    fn with_no_task_the_board_says_how_to_start_one() {
        let mut app = app(Scheme::Plain, vec![]);

        let screen = lines(&mut app, 100, 10).join("\n");

        assert!(
            screen.contains("No open tasks.") && screen.contains(" n new task"),
            "{screen}"
        );
    }

    #[test]
    fn the_bottom_line_shows_only_the_keys_that_work_now() {
        let bottom = |app: &mut App, width| lines(app, width, 24).pop().unwrap();

        let mut empty = app(Scheme::Plain, vec![]);
        assert_eq!(bottom(&mut empty, 100).trim(), "space keys   n new");

        let mut running = app(Scheme::Plain, vec![task(1, TaskState::Running, "", 1)]);
        let line = bottom(&mut running, 100);
        assert!(line.contains("enter open   s stop   n new"), "{line:?}");
        assert!(line.ends_with("n new   o task"), "{line:?}");

        let mut failed = app(Scheme::Plain, vec![task(1, TaskState::Failed, "", 1)]);
        let line = bottom(&mut failed, 100);
        assert!(
            line.contains("enter open   t fix   i talk   c recheck   D drop   n new"),
            "{line:?}"
        );

        let list = bottom(&mut failed, 80);
        assert!(list.contains("n new"), "{list:?}");
        assert!(!list.contains("move"), "{list:?}");
    }

    #[test]
    fn the_chosen_card_has_a_thick_border_and_the_others_a_thin_one() {
        let mut app = app(
            Scheme::Plain,
            vec![
                task(1, TaskState::Failed, "a", 1),
                task(2, TaskState::Failed, "b", 1),
            ],
        );

        let screen = lines(&mut app, 100, 30).join("\n");

        assert_eq!(screen.matches('┏').count(), 1, "{screen}");
        assert_eq!(
            screen.matches('╭').count(),
            1 + 1,
            "the detail box has one too"
        );
    }

    /// The rows inside the box under the board.
    fn boxed(app: &mut App, width: u16) -> Vec<String> {
        let rows = lines(app, width, 34);
        let inside = rows[27..31].iter();
        inside
            .map(|row| row.trim_matches(['│', ' ']).to_owned())
            .collect()
    }

    #[test]
    fn the_box_under_the_board_shows_the_reason_until_the_results_were_read() {
        let mut chosen = task(9, TaskState::Failed, "gate lint failed: exit code 101", 90);
        chosen.prompt = Some("Add rate limiting\nto the login endpoint".to_owned());
        let results = checked(results(&chosen), "lint", 101, OnFail::Fail);
        let mut app = app(Scheme::Plain, vec![chosen]);

        let before = boxed(&mut app, 120);
        give_results(&mut app, results);
        let after = boxed(&mut app, 120);

        let (reason, asked) = (
            "gate lint failed: exit code 101",
            "Add rate limiting to the login endpoint",
        );
        assert_eq!(before, [reason, "", "", asked]);
        assert_eq!(after[0], reason);
        assert!(after[2].starts_with("gates  ✗ lint  "), "{after:?}");
        assert!(after[2].ends_with("no changes yet"), "{after:?}");
        assert_eq!(after[3], asked);
    }

    #[test]
    fn the_box_shows_the_signals_the_gates_and_how_much_changed() {
        let (overview, results) = several_signals();
        let mut app = app(Scheme::Plain, vec![overview]);
        // The list of projects takes 22 columns, and the box has the rest.
        render(&mut app, 142, 34);
        give_results(&mut app, results);

        let [first, second, gates, _] = &boxed(&mut app, 142)[..] else {
            panic!()
        };

        assert!(
            first.starts_with("● protected file changed tests/login.rs   ● high risk …")
                && first.ends_with("   ● gate not passed lint"),
            "{first}"
        );
        assert!(second.starts_with("● no gate"), "{second}");
        assert!(gates.starts_with("gates  ✓ test  ✗ lint  "), "{gates}");
        assert!(gates.ends_with("2 commits, 3 files"), "{gates}");
    }

    #[test]
    fn signals_and_gates_that_do_not_fit_in_the_box_are_not_lost_without_a_word() {
        let (overview, mut results) = several_signals();
        let again = results.details.signals.clone();
        results.details.signals.extend(again);
        for number in 0..20 {
            results = checked(results, &format!("a-gate-{number}"), 0, OnFail::Fail);
        }
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 120, 34);
        give_results(&mut app, results);

        let rows = boxed(&mut app, 100);

        assert!(rows[1].ends_with('…'), "{rows:?}");
        assert!(rows[2].contains("✗ lint"), "what failed stays: {rows:?}");
        assert!(rows[2].contains(" more  "), "{rows:?}");
    }

    /// The row of the gates in the box of the only task, on a screen without colors that
    /// is `width` columns wide.
    fn gates_in_the_box((overview, results): (TaskOverview, Results), width: u16) -> String {
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, width, 34);
        app.settle_details();
        give_results(&mut app, results);
        boxed(&mut app, width).remove(2)
    }

    #[test]
    fn the_box_names_the_gates_that_have_not_run_with_marks_of_their_own() {
        let runs = gates_in_the_box(third_gate_runs(), 120);
        let all = "gates  ✓ format  ✓ lint  ⠋ test 1m 20s  · mutants  ";
        assert!(runs.starts_with(all), "{runs}");

        let failed = gates_in_the_box(second_gate_failed(), 120);
        let all = "gates  ✓ format  ✗ lint  - mutants did not run  - coverage did not run  ";
        assert!(failed.starts_with(all), "{failed}");

        // One that waits for another task is not one that only has not run yet.
        let waits = gates_in_the_box(last_gate_waits(None), 120);
        let all = "gates  ✓ format  ✓ lint  ✓ test  · mutants waits  ";
        assert!(waits.starts_with(all), "{waits}");
        assert_eq!(waits.matches("mutants").count(), 1, "{waits}");
    }

    #[test]
    fn the_box_of_a_task_from_before_the_names_were_recorded_shows_the_gates_that_began() {
        let (overview, results) = third_gate_runs();
        let runs = gates_in_the_box((overview, without_names(results)), 120);
        let (gates, changed) = runs.split_once("   ").unwrap();
        assert_eq!(gates, "gates  ✓ format  ✓ lint  ⠋ test 1m 20s");
        assert_eq!(changed.trim(), "1 commit, 1 file");

        let (overview, results) = second_gate_failed();
        let failed = gates_in_the_box((overview, without_names(results)), 120);
        let (gates, _) = failed.split_once("   ").unwrap();
        assert_eq!(gates, "gates  ✓ format  ✗ lint");
    }

    #[test]
    fn the_box_shows_only_the_gates_after_the_one_that_runs_as_still_to_come() {
        // The results are those from before the third gate began.
        let (overview, results) = third_gate_runs();
        let gates = ["test", "mutants", "coverage"].map(|name| (name, UnfinishedState::ToCome));
        let results = unfinished(results, &gates);
        let runs = gates_in_the_box((overview, results.clone()), 120);
        let all = "gates  ✓ format  ✓ lint  ⠋ test 1m 20s  · mutants  · coverage  ";
        assert!(runs.starts_with(all), "{runs}");

        // Between two gates, all of them are still to come.
        let between = TaskOverview {
            running_check: None,
            ..third_gate_runs().0
        };
        let row = gates_in_the_box((between, results), 120);
        let all = "gates  ✓ format  ✓ lint  · test  · mutants  · coverage  ";
        assert!(row.starts_with(all), "{row}");
    }

    #[test]
    fn the_box_shows_only_the_gates_of_the_last_run() {
        let (overview, results) = third_gate_runs();
        let mut results = unfinished(results, &[("old", UnfinishedState::DidNotRun)]);
        let old = results.details.unfinished_checks.clone();
        results.details.runs = 2;
        let mut results = unfinished(results, &[("new", UnfinishedState::ToCome)]);
        results.details.unfinished_checks.extend(old);
        let between = TaskOverview {
            running_check: None,
            ..overview
        };

        let row = gates_in_the_box((between, results), 120);

        assert!(row.starts_with("gates  · new   "), "{row}");
        assert!(!row.contains("old"), "{row}");
    }

    #[test]
    fn without_room_the_gates_that_passed_leave_the_box_first_and_then_those_to_come() {
        let long = |word: &str| format!("{word} of the gates with a name");
        let gates = ["one", "two", "bad", "now", "next", "final"];
        let (mut overview, _) = third_gate_runs();
        overview.running_check = verifying(19, (4, 6, &long("now")), 1).running_check;
        let mut all = results(&overview);
        for (name, code) in [("one", 0), ("two", 0), ("bad", 1)] {
            all = checked(all, &long(name), code, OnFail::Fail);
        }
        let to_come = ["next", "final"].map(long);
        let to_come = to_come.each_ref();
        let to_come = to_come.map(|name| (name.as_str(), UnfinishedState::ToCome));
        // The one that runs is in the overview.
        let runs = long("now");
        let runs = [(runs.as_str(), UnfinishedState::Running)];
        let all = unfinished(all, &[&runs[..], &to_come[..]].concat());

        let mut shown: Vec<String> = Vec::new();
        for width in (118..=260).rev() {
            let row = gates_in_the_box((overview.clone(), all.clone()), width);
            let names = gates.iter().filter(|name| row.contains(&long(name)));
            let mut names = names.copied().collect::<Vec<_>>().join(" ");
            if let Some((_, more)) = row.split_once('+') {
                names = format!("{names} +{}", more.split(' ').next().unwrap());
            }
            if shown.last() != Some(&names) {
                shown.push(names);
            }
        }

        assert_eq!(
            shown,
            [
                "one two bad now next final",
                "one bad now next final +1",
                "bad now next final +2",
                "bad now next +3",
                "bad now +4",
                "bad +5",
            ]
        );
    }

    #[test]
    fn the_box_is_left_out_when_the_height_has_no_room_for_it_and_one_card() {
        let tasks = vec![task(1, TaskState::Failed, "a", 1)];
        let mut app = app(Scheme::Plain, tasks);
        let mut with_box = |height| {
            let screen = lines(&mut app, 100, height).join("\n");
            screen.contains("─ 1 Task number 1")
        };

        // Above the cards, a card, the box with its border, and the last two rows.
        assert!(with_box(4 + 4 + 6 + 2));
        assert!(!with_box(4 + 4 + 6 + 2 - 1));
        assert!(!with_box(10));
    }

    #[test]
    fn the_columns_take_the_shares_of_the_design_and_ready_33_cells_where_there_is_room() {
        for (total, with_a_queue, folded) in [
            // Beside the list of projects in 118, 120, and 160 columns.
            (96, [19, 20, 28, 29], [11, 24, 28, 33]),
            (98, [19, 20, 28, 31], [11, 25, 29, 33]),
            (138, [27, 35, 43, 33], [11, 36, 57, 34]),
            // Without the list.
            (100, [20, 20, 28, 32], [11, 25, 31, 33]),
            (101, [20, 20, 28, 33], [11, 26, 31, 33]),
            (103, [20, 22, 28, 33], [11, 26, 33, 33]),
            (117, [23, 30, 31, 33], [11, 30, 43, 33]),
            // The shares alone are enough.
            (178, [35, 46, 56, 41], [11, 48, 75, 44]),
        ] {
            assert_eq!(column_widths(total, false), with_a_queue, "{total}");
            assert_eq!(column_widths(total, true), folded, "{total}");
        }
    }

    #[test]
    fn in_120_columns_a_ready_card_says_whether_its_pull_request_can_be_merged() {
        let queued = task(40, TaskState::Queued, "waits for a slot", 1);
        let needs_you = task(41, TaskState::Failed, "test: exit code 1", 1);
        for (more, expected) in [
            (
                vec![],
                [
                    "│ has other commits, ✓ checks… │",
                    "│ ✓ checks passed, needs an a… │",
                    "│ ✓ checks passed, draft       │",
                    "│ ▸ waits for GitHub           │",
                    "╰ ✓agent ✓gates -you ▸PR #214 ─╯",
                    "│ ▸ checks run                 │",
                    "│ ✓ ready to merge             │",
                ],
            ),
            (
                vec![queued, needs_you],
                [
                    "│ PR #217 has other commits… │",
                    "│ PR #216 ✓ checks passed, … │",
                    "│ PR #215 ✓ checks passed, … │",
                    "│ PR #214 ▸ waits for GitHub │",
                    "╰ ✓agent ✓gates -you ▸PR ────╯",
                    "│ PR #213 ▸ checks run       │",
                    "│ PR #212 ✓ ready to merge   │",
                ],
            ),
        ] {
            let mut app = app(Scheme::Plain, [ready_pull_requests(), more].concat());
            let screen = lines(&mut app, 120, 60).join("\n");
            for row in expected {
                assert!(screen.contains(row), "{row}\n{screen}");
            }
        }
    }

    #[test]
    fn a_card_of_every_column_has_room_for_14_cells_of_its_title_in_every_width() {
        let states = [
            TaskState::Queued,
            TaskState::Running,
            TaskState::Failed,
            TaskState::Passed,
        ];
        let titled = |(id, state)| TaskOverview {
            prompt: Some("Fix the crash!".to_owned()),
            ..task(id, state, "recorded", 1)
        };
        let all: Vec<TaskOverview> = (1..).zip(states).map(titled).collect();
        for width in 100..=160 {
            // With a queue, and with that column folded.
            for tasks in [&all[..], &all[1..]] {
                let mut app = app(Scheme::Plain, tasks.to_vec());
                let screen = lines(&mut app, width, 14).join("\n");
                let whole = screen.matches(" Fix the crash! ").count();
                assert_eq!(whole, tasks.len(), "{width}\n{screen}");
            }
        }
    }

    #[test]
    fn the_columns_keep_their_widths_when_a_task_moves_to_a_column_that_was_empty() {
        let columns_with = |states: [TaskState; 2]| {
            let tasks = (1..)
                .zip(states)
                .map(|(id, state)| task(id, state, "", 1))
                .collect();
            let mut app = app(Scheme::Plain, tasks);
            render(&mut app, 120, 34);
            app.hits.columns.clone()
        };
        let (runs, failed, passed) = (TaskState::Running, TaskState::Failed, TaskState::Passed);

        let before = columns_with([runs, runs]);

        assert_eq!(before.len(), 4);
        for states in [
            [runs, failed],
            [runs, passed],
            [failed, passed],
            [passed, passed],
        ] {
            assert_eq!(columns_with(states), before, "{states:?}");
        }
    }

    #[test]
    fn without_color_the_states_the_chosen_task_and_the_part_with_the_keys_can_be_told_apart() {
        let states = || {
            vec![
                task(1, TaskState::Queued, "waits for a slot", 1),
                task(2, TaskState::Preparing, "a slot became free", 1),
                task(3, TaskState::Running, "setup finished", 1),
                verifying(4, (1, 2, "lint"), 1),
                task(5, TaskState::NeedsReview, "nothing changed", 1),
                task(6, TaskState::Failed, "test: exit code 1", 1),
                task(7, TaskState::Error, "agent: exit code 1", 1),
                task(8, TaskState::Passed, "every check passed", 1),
            ]
        };
        for (width, height) in [(80, 24), (200, 40)] {
            let mut app = app(Scheme::Plain, states());
            let buffer = render(&mut app, width, height);
            let plain =
                |cell: &ratatui::buffer::Cell| (cell.fg, cell.bg) == (Color::Reset, Color::Reset);
            assert!(buffer.content.iter().all(plain));

            let mut seen = std::collections::BTreeSet::new();
            let mut chosen = Vec::new();
            let cards = app.hits.cards.clone();
            assert_eq!(cards.len(), 8);
            for (area, id) in &cards {
                let rows = (area.y..area.bottom()).map(|y| {
                    let cells = (area.x..area.right()).map(|x| buffer[(x, y)].symbol());
                    cells.collect::<String>()
                });
                let card = rows.collect::<Vec<_>>().join("\n");
                let mark = card.chars().find(|char| "·⠋?✗!✓".contains(*char));
                let overview = app.spaces.shown().live.task(*id).unwrap();
                let why = crate::card::reason(overview, now());
                assert!(card.contains(&why), "{card}");
                assert!(seen.insert((mark.unwrap(), why)), "{card}");
                if card.contains('┏') || card.contains('▌') {
                    chosen.push(Some(*id));
                }
            }
            assert_eq!(chosen, [app.spaces.shown().selected]);

            let overview = app.spaces.shown().selected_task().unwrap().clone();
            open(&mut app, results(&overview), &named);
            for (key, pane) in [('h', Pane::List), ('l', Pane::Text)] {
                app.event(Event::Key(KeyCode::Char(key).into()));
                let buffer = render(&mut app, width, height);
                let hits = app.hits.dialog.as_ref().unwrap();
                for (area, has_the_keys) in [
                    (hits.list, pane == Pane::List),
                    (hits.text, pane == Pane::Text),
                ] {
                    let corner = buffer[(area.x, area.y)].modifier;
                    assert_eq!(corner.contains(Modifier::BOLD), has_the_keys);
                    assert_eq!(corner.contains(Modifier::DIM), !has_the_keys);
                }
            }
        }
    }

    #[test]
    fn what_is_under_the_pointer_is_lighter() {
        let mut app = app(Scheme::Dark, vec![task(1, TaskState::Running, "", 1)]);
        render(&mut app, 120, 34);
        let &(button, _) = app.hits.buttons.last().unwrap();
        let ground = |app: &mut App, x, y| {
            app.event(Event::Mouse(MouseEvent {
                kind: MouseEventKind::Moved,
                column: x,
                row: y,
                modifiers: KeyModifiers::NONE,
            }));
            let color = render(app, 120, 34)[(button.x, button.y)].bg;
            app.theme.name(color)
        };

        assert_eq!(ground(&mut app, button.x, button.y), "hover");
        assert_eq!(ground(&mut app, button.x, button.y - 1), "surface");
    }

    #[test]
    fn a_column_that_does_not_fit_counts_the_cards_above_and_below() {
        let tasks: Vec<TaskOverview> = (1..=12)
            .map(|id| task(id, TaskState::Failed, "a", 1))
            .collect();
        let mut app = app(Scheme::Plain, tasks);
        render(&mut app, 100, 24);

        let screen = lines(&mut app, 100, 24).join("\n");
        assert!(screen.contains("↓ 10 more"), "{screen}");

        for _ in 0..11 {
            app.step(1);
        }
        let screen = lines(&mut app, 100, 24).join("\n");
        assert!(screen.contains("Needs you ↑10 "), "{screen}");
        assert!(!screen.contains('↓'), "{screen}");
        assert!(
            screen.contains("┏━ ✗ 1 ━"),
            "the chosen card is in view: {screen}"
        );
    }

    #[test]
    fn an_empty_queue_folds_to_its_heading_and_the_others_get_its_room() {
        let mut with_queue = app(
            Scheme::Plain,
            vec![
                task(1, TaskState::Queued, "waits", 1),
                task(2, TaskState::Failed, "f", 1),
            ],
        );
        let mut without = app(Scheme::Plain, vec![task(2, TaskState::Failed, "f", 1)]);

        let wide = lines(&mut with_queue, 100, 30);
        let folded = lines(&mut without, 100, 30);

        assert!(folded[2].starts_with(" Queued 0  "), "{:?}", folded[2]);
        let rule = |line: &str| line.chars().filter(|&char| char == '━').count();
        assert!(rule(&folded[3]) > rule(&wide[3]));
    }

    /// Text that tries to change the screen, and text that is hard to measure.
    fn hostile() -> Vec<TaskOverview> {
        let escapes = "evil\u{1b}[2J\u{1b}]0;title\u{7}\u{202e}reversed\u{2066}\r\n\u{0}\u{7f}\u{85}\u{9b}31m";
        let wide = "検索結果を新しい順に並べ替える 👨\u{200d}👩\u{200d}👧 ที่นี่ हिन्दी e\u{301}";
        let huge = "x".repeat(1 << 20);
        let states = [
            TaskState::Queued,
            TaskState::Preparing,
            TaskState::Running,
            TaskState::Verifying,
            TaskState::Passed,
            TaskState::Failed,
            TaskState::Error,
            TaskState::NeedsReview,
            TaskState::Error,
            TaskState::Passed,
            TaskState::Merged,
        ];
        let prompts = [escapes, wide, &huge, "\n\n", escapes];
        let mut all: Vec<TaskOverview> = states
            .into_iter()
            .enumerate()
            .map(|(index, state)| {
                let mut overview = task(
                    u64::try_from(index).unwrap() + 1,
                    state,
                    [escapes, wide, &huge][index % 3],
                    index as u64 * 4000,
                );
                overview.prompt = Some(prompts[index % prompts.len()].to_owned());
                overview.task.branch = escapes.to_owned();
                if state == TaskState::Verifying {
                    overview.running_check = Some(CheckStarted {
                        name: escapes.to_owned(),
                        number: 1,
                        total: 2,
                    });
                }
                overview
            })
            .collect();
        // A pull request with every kind of text that GitHub brings.
        let said = with_check(github(), escapes, PullRequestCheckOutcome::Failed);
        let said = with_review(said, escapes, ReviewVerdict::ChangesRequested, false);
        let mut said = conflicting(said, Some(&[escapes]));
        said.base = escapes.to_owned();
        let mut hostile = with_status(20, said, 4000);
        hostile.prompt = Some(escapes.to_owned());
        all.push(hostile);
        all
    }

    #[test]
    fn escape_sequences_direction_overrides_and_wide_characters_cannot_break_the_screen() {
        let mut cards_checked = 0;
        for width in 1..=140 {
            for height in [1, 2, 3, 6, 12, 24, 40] {
                let mut app = app(Scheme::Dark, hostile());
                let buffer = render(&mut app, width, height);

                for y in 0..height {
                    for x in 0..width {
                        let symbol = buffer[(x, y)].symbol();
                        assert!(
                            !symbol.chars().any(controls),
                            "{width}x{height}: {symbol:?} at {x},{y}"
                        );
                    }
                }
                for &(area, id) in &app.hits.cards {
                    if app.layout != crate::app::Layout::Columns || area.height != 4 {
                        continue;
                    }
                    cards_checked += 1;
                    let at = |x, y| buffer[(x, y)].symbol().to_owned();
                    let (left, right) = (area.x, area.x + area.width - 1);
                    let (top, bottom) = (area.y, area.y + 3);
                    let chosen = app.spaces.shown().selected == Some(id);
                    let (corners, side) = if chosen {
                        (["┏", "┓", "┗", "┛"], "┃")
                    } else {
                        (["╭", "╮", "╰", "╯"], "│")
                    };
                    let found = [
                        at(left, top),
                        at(right, top),
                        at(left, bottom),
                        at(right, bottom),
                    ];
                    assert_eq!(found, corners, "{width}x{height}: corners of task {id}");
                    for row in [top + 1, top + 2] {
                        assert_eq!(
                            [at(left, row), at(right, row)],
                            [side, side],
                            "{width}x{height}: sides of task {id}"
                        );
                    }
                }
            }
        }
        assert!(cards_checked > 500, "{cards_checked}");
    }

    #[test]
    fn a_row_drawn_over_wide_characters_leaves_nothing_of_them_on_the_terminal() {
        let size = std::num::NonZeroU16::new;
        let mut screen = vt100::Parser::new(size(24).unwrap(), size(80).unwrap(), 0);
        let wide = |id, seconds| {
            let mut overview = task(id, TaskState::Passed, "ok", seconds);
            overview.prompt = Some("検索結果を新しい順に並べ替える".to_owned());
            overview
        };
        let narrow = |id, seconds| {
            let mut overview = task(id, TaskState::Passed, "ok", seconds);
            overview.prompt = Some("a b c d e f g h i j k l m n o p".to_owned());
            overview
        };
        let options = ratatui::TerminalOptions {
            viewport: ratatui::Viewport::Fixed(ratatui::layout::Rect::new(0, 0, 80, 24)),
        };
        let backend = ratatui::backend::CrosstermBackend::new(&mut screen);
        let mut terminal = ratatui::Terminal::with_options(backend, options).unwrap();
        let mut expected = String::new();
        for tasks in [
            vec![wide(1, 1), narrow(2, 1)],
            vec![narrow(1, 1), wide(2, 1)],
            vec![narrow(1, 1), narrow(2, 1)],
        ] {
            let mut app = app(Scheme::Dark, tasks);
            terminal
                .draw(|frame| super::draw(&mut app, crate::fixtures::now(), frame))
                .unwrap();
            expected = text(&render(&mut app, 80, 24));
        }
        drop(terminal);

        let shown: Vec<String> = screen
            .screen()
            .rows(0, 80)
            .map(|row| row.trim_end().to_owned())
            .collect();
        assert_eq!(shown.join("\n"), expected);
    }

    #[test]
    fn the_list_cuts_what_does_not_fit_on_its_row() {
        let mut app = app(Scheme::Plain, hostile());

        for line in lines(&mut app, 60, 30) {
            assert!(crate::text::width(&line) <= 60, "{line:?}");
        }
    }

    #[test]
    fn the_list_shows_the_issue_beside_the_number_if_the_title_keeps_some_room() {
        let mut with_issue = task(4, TaskState::Running, "", 180);
        with_issue.issue = Some(issue(52));
        let tasks = vec![with_issue, task(12, TaskState::Running, "", 180)];
        let mut app = app(Scheme::Plain, tasks);

        let mut row = |width, number: &str| {
            let rows = lines(&mut app, width, 24);
            let found = rows.iter().find(|row| row.contains(number));
            found.unwrap_or_else(|| panic!("{rows:#?}")).clone()
        };
        // The reasons and the ages stay in their columns, and the other title too.
        let wide = |start: &str| format!("{start:<42}{:<35}3m", "the agent works");
        assert_eq!(row(80, "⠋ 12"), wide(" ▌⠋ 12  Task number 12"));
        assert_eq!(row(80, "⠋  4"), wide("  ⠋  4 ─ #52 Task number 4"));
        // 8 cells for the title, and one fewer.
        assert_eq!(row(24, "⠋  4"), "  ⠋  4 ─ #52 Task nu…3m");
        assert_eq!(row(23, "⠋  4"), "  ⠋  4  Task number…3m");
    }

    #[test]
    fn the_verifying_card_names_the_gate_that_runs() {
        let mut app = app(Scheme::Plain, vec![verifying(3, (2, 4, "lint"), 5)]);

        let screen = lines(&mut app, 100, 30).join("\n");

        assert!(screen.contains("gate 2 of 4: lint"), "{screen}");
    }
}
