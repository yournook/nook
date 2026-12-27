//! Drawing the whole screen: the first row, the board or the list, the box under
//! the board, and the last rows.

use std::time::{Duration, SystemTime};

use nook_client::clock::Now;
use nook_core::event::CheckOutcome;
use nook_core::status::UnfinishedState;
use nook_core::stop::Stop;
use nook_core::task::Task;
use ratatui::Frame;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use crate::action::Action;
use crate::app::{App, Board, Bottom, Group, Layout, LeaveKey, Link};
use crate::canvas::{Canvas, THIN};
use crate::card::{self, CARD_HEIGHT, Standing, age, fit_reason, reason, text_styles, title};
use crate::details::{fit_about, kind_of, was_looked_at};
use crate::form_view::centered;
use crate::motion::{Mark, Motion};
use crate::number::Numbered;
use crate::parts::{Button, Look, columns, message, scrolled};
use crate::project_form::stop_sentence;
use crate::project_group::Card;
use crate::projects::{DOCK_WIDTH, LIST_WIDTH};
use crate::reader::Results;
use crate::relations::{Relations, with_notes};
use crate::space::{Space, Spaces};
use crate::text::{fit, width, wrap};
use crate::theme::{BEHIND_A_TASK, BESIDE_THE_LIST, Hue};
use crate::ui::{Area, Does, Hits, Ui};
use crate::{
    agree_view, behind_view, closed, dialog, form_view, help_view, menu, new_project_view, number,
    project_form_view, projects_view, talk, talk_view, usage,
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
    let board = app.board();
    let theme = app.theme;
    let look = app.look();
    let is_covered = app.details.is_some() || app.closed.is_some();
    let mut places = Vec::new();
    let mut ui = Ui {
        canvas: Canvas::new(frame.buffer_mut()),
        look: Look {
            // The board behind an open task or list cannot be clicked.
            pointer: look.pointer.filter(|_| !is_covered),
            ..look
        },
        hits: &mut places,
    };
    ui.fill(area, Hue::Ground);
    head(app, &board, &mut ui, area.row(0));
    let field_is_open = matches!(app.bottom, Bottom::Find(_) | Bottom::Command(_));
    if field_is_open {
        // In an open field, their keys would be letters.
        ui.hits.retain(|(_, does)| !matches!(does, Does::Key(_)));
    }
    let mut beside = area;
    if app.is_docked() {
        beside.take_left(LIST_WIDTH);
    }
    match app.layout {
        _ if board.is_empty() => empty(app, &mut ui, beside),
        Layout::Columns => board_of(app, &board, &mut ui, beside),
        Layout::List => list(app, &board, &mut ui, beside),
    }
    // Without a project, nothing is on the board that could step back.
    if app.list_has_keys() && !app.spaces.is_empty() {
        let mut behind = beside;
        behind.take_top(1);
        behind.take_bottom(1);
        ui.canvas.within(behind).fade(theme, BESIDE_THE_LIST);
    }
    let shows_list = app.shows_the_list();
    if shows_list {
        projects_view::draw(app, &mut ui, area);
    }
    let mut last = area.row(area.height.saturating_sub(1));
    if is_covered || !field_is_open {
        foot_of(app, &board, &mut ui, last);
    }
    let mut in_the_terminal = None;
    if is_covered {
        ui.hits.push((area, Does::Nothing));
        ui.canvas.fade(theme, BEHIND_A_TASK);
        ui.look = look;
        if app.details.is_none() {
            last = closed::draw(app, &mut ui, area).unwrap_or(last);
        } else if app.talk.is_some() {
            if let Some(drawn) = talk_view::draw(app, &mut ui, area) {
                (last, in_the_terminal) = (drawn.last, drawn.cursor);
            }
        } else {
            last = dialog::draw(app, &mut ui, area).unwrap_or(last);
        }
    }
    // What is said about the board does not cover the list that stands beside it.
    let said = if shows_list && !is_covered {
        LIST_WIDTH
    } else {
        0
    };
    let mut second = area.row(1);
    second.take_left(said);
    notice(app, &mut ui, second);
    if app.is_covered() {
        in_the_terminal = None;
    }
    let in_a_dialog = dialogs(app, &mut ui, area);
    let cursor = bottom(app, &mut ui, last, said)
        .or(in_a_dialog)
        .or(in_the_terminal);
    app.turns_in = turns_in(&board, &ui.canvas, look.motion);
    ui.canvas.fit(theme);
    app.hits.places = places;
    if let Some((x, y)) = cursor {
        frame.set_cursor_position((x, y));
    }
}

/// Draws the dialogs that are over everything else. Returns where the cursor belongs, if
/// one of them has a field with the keys.
fn dialogs(app: &mut App, ui: &mut Ui<'_>, area: Rect) -> Option<(u16, u16)> {
    if !app.is_covered() {
        return None;
    }
    ui.look = app.look_on_top();
    let in_the_usage = usage::draw(app, ui, area);
    if app.has_dialog() {
        // Also where a small window has no room for the dialog.
        ui.hits.push((area, Does::Nothing));
    }
    // The name of another machine is seen above each dialog. The others leave its row free.
    let mut below = area;
    below.take_top(u16::from(app.machine.name().is_some()));
    let cursor = form_view::draw(app, ui, below);
    let cursor = cursor.or(behind_view::draw(app, ui, below));
    let cursor = cursor.or(project_form_view::draw(app, ui, below));
    new_project_view::draw(app, ui, below);
    menu::draw(app, ui, below);
    help_view::draw(app, ui, area);
    agree_view::draw(app, ui, area);
    // It can be over a dialog that asks before something is done.
    number::draw(app, ui, area);
    cursor.filter(|_| app.number.is_none()).or(in_the_usage)
}

/// How long it is until a mark on the screen turns, if one does. A dialog can be over
/// every such mark, and a long list can have them out of view, so what counts is what
/// was drawn.
fn turns_in(board: &Board<Card>, canvas: &Canvas<'_>, motion: Motion) -> Option<Duration> {
    let turns = motion.is_on
        && !board.column(Group::Working).is_empty()
        && canvas.shows(motion.symbol(Mark::Runs));
    turns.then(|| motion.next_turn())
}

/// The last row: what can be done now, and at the right the usage of the agents, whose
/// place does not depend on the buttons.
fn foot_of(app: &App, board: &Board<Card>, ui: &mut Ui<'_>, last: Rect) {
    let all = if app.list_has_keys() {
        projects_view::buttons(app)
    } else {
        buttons_of(app, board)
    };
    ui.fill(last, Hue::Panel);
    let mut row = last;
    usage::on_the_board(app, ui, &mut row);
    ui.foot(row, &all, "");
}

/// A number of the first row.
struct Count {
    text: String,
    style: Style,
    /// Whether its background goes on for a cell at each side.
    is_filled: bool,
    /// What a click on it does.
    does: Option<Does>,
}

/// The numbers of the first row, with the most important one first.
fn counts(app: &App, board: &Board<Card>) -> Vec<Count> {
    let theme = app.theme;
    let count = |text: String| Count {
        text,
        style: theme.fg(Hue::Dim),
        is_filled: false,
        does: None,
    };
    let need = board.column(Group::NeedsYou).len();
    let queued = board.column(Group::Queued).len();
    let elsewhere = app.elsewhere();
    let mut all = Vec::new();
    if !app.spaces.is_empty() {
        all.push(if need > 0 {
            Count {
                style: theme.filled(Hue::Yellow).add_modifier(Modifier::BOLD),
                is_filled: true,
                ..count(format!("{need} need you"))
            }
        } else if elsewhere.waiting > 0 {
            count("0 need you".to_owned())
        } else {
            count("nothing needs you".to_owned())
        });
        if elsewhere.waiting > 0 && !app.shows_the_list() {
            let mark = if elsewhere.is_marked { "●" } else { "" };
            all.push(Count {
                style: theme.bold(Hue::Yellow),
                does: (!app.list_has_keys()).then_some(Does::OpenProjects),
                ..count(format!("{mark}+{} elsewhere", elsewhere.waiting))
            });
        }
        // Each project has its own limit, so those of a group are added up.
        let on_the_board = app.spaces.on_the_board();
        let limits = on_the_board.iter().map(|space| {
            let limit = space.live.slots()?.max_parallel?;
            Some(limit.get())
        });
        let max: Option<usize> = limits.sum();
        let max = max.map_or(String::new(), |max| format!("/{max}"));
        all.push(count(format!("{}{max} running", board.running)));
    }
    if queued > 0 {
        all.push(count(format!("{queued} queued")));
    }
    if board.closed > 0 {
        all.push(Count {
            does: Some(Does::Key(KeyCode::Char('v').into())),
            ..count(format!("{} closed", board.closed))
        });
    }
    all
}

/// The most columns of the name of the project that the numbers of the first row leave to it,
/// if the row names another machine too.
const PROJECT_KEEPS: u16 = 12;

/// The first row.
fn head(app: &App, board: &Board<Card>, ui: &mut Ui<'_>, row: Rect) {
    let theme = ui.theme();
    let mut counts = counts(app, board);
    // Each has two empty cells before it.
    let wanted = |counts: &[Count]| -> u16 {
        let widths = counts.iter().map(|count| 2 + columns(&count.text));
        widths.sum()
    };
    ui.fill(row, Hue::Panel);
    let mut rest = row.inset();
    ui.put_next(&mut rest, "nook", theme.bold(Hue::Mauve));
    rest.take_left(1);
    let label = &app.board_name();
    let mut project_keeps = 2;
    if let Some(machine) = app.machine.name_in(usize::from(row.width / 3)) {
        // A dialog can cover the notice, but not this.
        let (mark, hue) = match app.spaces.shown().link {
            Link::Lost(_) => (" !", Hue::Red),
            _ => ("", Hue::Blue),
        };
        for (text, style) in [
            ("on", theme.fg(Hue::Dim)),
            (&format!("{machine}{mark}"), theme.bold(hue)),
            ("·", theme.fg(Hue::Dim)),
        ] {
            ui.put_next(&mut rest, text, style);
            rest.take_left(1);
        }
        project_keeps += columns(label).min(PROJECT_KEEPS);
    }
    // Drop the counts from the right until the name of the project has some room.
    while !counts.is_empty() && rest.width < project_keeps + wanted(&counts) {
        counts.pop();
    }
    let mut at_the_right = rest.take_right(wanted(&counts));
    for count in counts {
        at_the_right.take_left(2);
        let place = ui.put_next(&mut at_the_right, &count.text, count.style);
        if count.is_filled {
            ui.canvas.put(place.x - 1, row.y, " ", count.style);
            ui.canvas.put(place.right(), row.y, " ", count.style);
        }
        ui.hits.extend(count.does.map(|does| (place, does)));
    }

    let help_width = columns(" ? help ") + 1;
    let has_help = rest.width >= help_width + 2 + project_keeps;
    let mut room = rest;
    room.take_right(if has_help { help_width } else { 0 });
    let mut name = ui.put_next(&mut room, label, theme.bold(Hue::Text));
    if let Some(group) = app.spaces.shown_group() {
        let of = format!(" group of {}", group.members.len());
        if columns(&of) <= room.width {
            name.width += ui.put(room, &of, theme.fg(Hue::Dim)).width;
        }
    }
    if !app.spaces.is_empty() && !app.list_has_keys() {
        ui.hits.push((name, Does::OpenProjects));
    }
    if has_help {
        rest.take_left(name.width + u16::from(name.width > 0));
        let help = Button::new(KeyCode::Char('?'), "?", "help");
        ui.buttons(rest, &[help]);
    }
}

/// Whether the second row says something.
fn has_notice(app: &App) -> bool {
    let space = noticed(app);
    has_no_link(space)
        || app.waits.is_some()
        || space.live.stop().is_some()
        || app.space_with_issues().live.issues().is_some()
}

fn has_no_link(space: &Space) -> bool {
    !matches!(space.link, Link::Connecting | Link::Live)
}

/// The project of the board that the second row is about: the first whose tasks may be out of
/// date, or else the first that is stopped.
fn noticed(app: &App) -> &Space {
    let spaces = app.spaces.on_the_board();
    let lost = spaces.iter().find(|space| has_no_link(space));
    let noticed = lost.or(spaces.iter().find(|space| space.live.stop().is_some()));
    noticed.copied().unwrap_or(app.spaces.shown())
}

/// Says in the second `row` that the tasks may be out of date, or else that the daemon has not
/// answered yet, or else that the project is stopped, or else how far its issues are read, also
/// behind an open task.
fn notice(app: &App, ui: &mut Ui<'_>, mut row: Rect) {
    let space = noticed(app);
    // The daemon is the same for all projects of a group. What is about one names it.
    let project = app.names(space).map(|label| format!("{label}: "));
    let project = project.unwrap_or_default();
    let (notice, hue) = match &space.link {
        Link::Connecting | Link::Live => match (app.waits, space.live.stop()) {
            (Some(waits), _) => {
                let waits = waits.as_secs();
                let waits = format!("Waiting for the daemon to answer, for {waits} s now.");
                (waits, Hue::Yellow)
            }
            (None, Some(stop)) => {
                let said = stopped(app, (&project, stop), row.width.saturating_sub(2));
                (said, Hue::Yellow)
            }
            (None, None) => return agree_view::line(app, ui, row),
        },
        Link::Lost(reason) => (app.machine.lost(reason, row.width.into()), Hue::Red),
        Link::Refused(reason) => (project + &app.machine.refused(reason), Hue::Red),
        Link::OtherVersion => (app.machine.other_version_notice(), Hue::Red),
    };
    ui.fill(row, Hue::Ground);
    row.take_left(1);
    ui.put(row, &notice, ui.theme().bold(hue));
}

/// That the project is stopped and why, cut so that the keys that start it again are seen in
/// `room` columns. On the board of a group, it begins with the name of the `project`, which
/// has to be chosen first.
fn stopped(app: &App, (project, stop): (&str, &Stop), room: u16) -> String {
    let keys = match (app.spaces.shown_group(), app.list_has_keys()) {
        (Some(_), _) => "Choose it in the list, and s starts it again.",
        (None, true) => "s starts it again.",
        (None, false) => "ctrl+p and then s starts it again.",
    };
    let room = usize::from(room).saturating_sub(width(keys) + 4);
    let said = format!("{project}{}", stop_sentence(stop));
    format!("■ {}. {keys}", fit(&said, room))
}

/// One line in the middle of a board without a task.
fn empty(app: &App, ui: &mut Ui<'_>, area: Rect) {
    let has_projects = !app.spaces.is_empty();
    let link = &app.spaces.shown().link;
    let connecting = app.machine.connecting();
    let text = match link {
        _ if !has_projects => "No projects yet. n adds one.",
        Link::Connecting => &connecting,
        Link::Live => "No open tasks.",
        Link::Lost(_) | Link::Refused(_) | Link::OtherVersion => return,
    };
    let text = fit(text, usize::from(area.width).saturating_sub(2));
    let middle = area.height / 2;
    let row = centered(area.row(middle), columns(&text), 1);
    ui.put(row, &text, ui.theme().bold(Hue::Text));
    if *link == Link::Live && has_projects && middle + 4 < area.height {
        let button = Button::new(KeyCode::Char('n'), "n", "new task");
        let width = columns(" n new task ").min(area.width);
        ui.buttons(centered(area.row(middle + 2), width, 1), &[button]);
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

fn board_of(app: &mut App, board: &Board<Card>, ui: &mut Ui<'_>, mut area: Rect) {
    let folded = board.column(Group::Queued).is_empty();
    let widths = column_widths(area.width, folded);
    let has_box = area.height >= ABOVE_CARDS + CARD_HEIGHT + BOX_HEIGHT + BELOW_BODY;
    area.take_top(2);
    area.take_bottom(BELOW_BODY);
    let below = if has_box { BOX_HEIGHT } else { 0 };
    let below = area.take_bottom(below);
    for (group, width) in Group::COLUMNS.into_iter().zip(widths) {
        draw_column(app, board.column(group), group, ui, area.take_left(width));
    }
    let selected = app.spaces.selected();
    if has_box && let Some((space, overview)) = selected.and_then(|card| app.spaces.find(card)) {
        box_below(app, (space, overview), ui, below);
    }
}

fn draw_column(app: &mut App, cards: &[Card], group: Group, ui: &mut Ui<'_>, column: Rect) {
    let theme = ui.theme();
    ui.hits.push((column, Does::Column(group)));
    let mut area = column;
    area.take_right(1);
    let mut top = area.take_top(2);
    top.take_left(1);
    top.take_right(1);

    let total = cards.len();
    // Each card has an empty row after it, which the last one does not need.
    let slot = usize::from(CARD_HEIGHT + 1);
    let room = usize::from(area.height);
    let visible = if total * slot <= room + 1 {
        total
    } else {
        (room / slot).max(1)
    };
    let has_keys = app.list_has_keys();
    let selected = app.spaces.selected();
    let at = selected.and_then(|card| cards.iter().position(|&other| other == card));
    let scroll = &mut app.spaces.scrolls_mut().0[group.column()];
    let first = scrolled(*scroll, at.map(|at| at..=at), visible, total);
    *scroll = first;

    let heading = theme.bold(group.hue());
    let mut row = top.row(0);
    ui.put_next(&mut row, group.title(), heading);
    let count = total.to_string();
    if row.width > columns(&count) {
        ui.put_last(&mut row, &count, heading);
        row.take_left(1);
        let above = format!("↑{first}");
        if first > 0 && row.width > columns(&above) {
            ui.put(row, &above, theme.fg(Hue::Dim));
        }
    }
    let rule = if group == Group::NeedsYou {
        "━"
    } else {
        "─"
    };
    let style = theme.fg(group.hue());
    let mut ui = ui.within(column);
    ui.canvas.repeat(top.x, top.y + 1, rule, top.width, style);

    let mut ui = ui.within(area);
    let mut y = area.y;
    let selected = selected.filter(|_| !has_keys);
    for &task in cards.iter().skip(first).take(visible) {
        let Some((space, overview)) = app.spaces.find(task) else {
            continue;
        };
        let card = Rect {
            y,
            height: CARD_HEIGHT,
            ..area
        };
        ui.hits.push((card.intersection(area), Does::Task(task)));
        let relations = related(space, overview, selected);
        let project = app.names(space);
        let named = (overview, project.as_deref());
        let chosen = selected == Some(task);
        card::draw(&mut ui, card, named, chosen, relations, app.now());
        y += CARD_HEIGHT + 1;
    }
    let below = total - first - visible;
    if below > 0 {
        let more = format!("↓ {below} more");
        let dim = theme.fg(Hue::Dim);
        ui.canvas.put(area.x + 2, y - 1, &more, dim);
    }
}

/// How a task of `space` belongs to the `selected` one. The tasks of two projects do not
/// belong together.
fn related(space: &Space, overview: &Task, selected: Option<Card>) -> Relations {
    let selected = selected.filter(|card| card.space == space.number);
    let selected = selected.and_then(|card| space.live.task(card.task));
    Relations::of(overview, selected, &space.live)
}

/// The box under the board with more of the chosen task.
fn box_below(app: &App, (space, overview): (&Space, &Task), ui: &mut Ui<'_>, area: Rect) {
    let theme = ui.theme();
    let hue = Standing::of(overview).hue;
    ui.fill(area, Hue::Panel);
    let room = usize::from(area.width).saturating_sub(6);
    let project = app.names(space).map(|label| format!(" · {label}"));
    let project = project.unwrap_or_default();
    let heading = format!("task {}{project}  {}", overview.id, title(overview));
    let heading = fit(&heading, room);
    let mut inner = ui.titled(area, (&THIN, theme.fg(hue)), (&heading, hue));
    inner.take_left(1);
    inner.take_right(2);
    // Behind a dialog about another project, what is read is of a task of that one.
    let is_of_it = space.number == app.spaces.shown().number;
    let results = app.glance().filter(|_| is_of_it);
    let top = inner.take_top(2);
    match results {
        Some(results) if !results.details.signals.is_empty() => signals(app, results, ui, top),
        _ => {
            let [_, style] = text_styles(theme, overview, false);
            let pull_request = Numbered::in_reason(overview);
            let lines = wrap(&reason(overview, app.now()), top.width.into(), 2);
            for (line, mut row) in lines.iter().zip(top.rows()) {
                ui.put_linked(&mut row, line, style, pull_request.as_ref());
            }
        }
    }
    if let Some(results) = results {
        gates(overview, results, ui, inner.row(0));
    }
    let mut row = inner.row(1);
    if let Some(issue) = Numbered::issue_of(overview) {
        let mut name = issue.name();
        if overview.by_label {
            // A narrow card has no room for the word.
            name = name.replace("issue", "sync");
        }
        ui.put_linked(&mut row, &name, theme.fg(Hue::Blue), Some(&issue));
        row.take_left(2);
    }
    let asked = overview.prompt.as_deref().unwrap_or("not recorded");
    ui.put(row, asked, theme.fg(Hue::Dim));
}

/// The signals in two rows, with `…` at the end if there are more.
fn signals(app: &App, results: &Results, ui: &mut Ui<'_>, area: Rect) {
    let canvas = &mut ui.canvas;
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
fn gates_of<'a>(overview: &'a Task, results: &'a Results, motion: Motion) -> Vec<Gate<'a>> {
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
    let waits = overview.waiting_check.as_ref().map(|check| Gate {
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
fn gates(overview: &Task, results: &Results, ui: &mut Ui<'_>, mut row: Rect) {
    let theme = ui.theme();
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
    ui.put_last(&mut row, &changed, dim);
    row.take_right(2);
    let room = usize::from(row.width);
    ui.put_next(&mut row, "gates", dim);
    row.take_left(2);

    let mut all = gates_of(overview, results, ui.look.motion);
    if all.is_empty() {
        ui.put(row, "none has run", dim);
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
        let left = usize::from(row.width.saturating_sub(2));
        let left = left.saturating_sub(room_for_more(all.len()));
        // A long name leaves the room to what is said after it.
        let name = fit(gate.name, left.saturating_sub(width(&gate.more)));
        let text = fit(&format!("{name}{}", gate.more), left);
        let text = format!("{} {text}", gate.mark);
        ui.put_next(&mut row, &text, theme.fg(gate.hue));
        row.take_left(2);
    }
    if all.len() < total {
        let more = format!("+{} more", total - all.len());
        ui.canvas.put(row.x, row.y, &more, dim);
    }
}

/// A row of the list.
enum Row {
    Heading(Group, usize),
    Task(Card),
}

fn list(app: &mut App, board: &Board<Card>, ui: &mut Ui<'_>, mut area: Rect) {
    let theme = ui.theme();
    let dim = theme.fg(Hue::Dim);
    let has_keys = app.list_has_keys();
    area.take_top(1 + u16::from(has_notice(app)));
    area.take_bottom(BELOW_BODY);
    ui.hits.push((area, Does::List));
    let mut rows = Vec::new();
    for group in Group::LIST {
        let cards = board.column(group);
        if !cards.is_empty() {
            rows.push(Row::Heading(group, cards.len()));
            rows.extend(cards.iter().map(|&card| Row::Task(card)));
        }
    }
    let total = rows.len();
    let height = usize::from(area.height);
    let visible = if total <= height {
        total
    } else {
        height.saturating_sub(1)
    };
    let selected = app.spaces.selected();
    let at = rows
        .iter()
        .position(|row| matches!(row, Row::Task(card) if selected == Some(*card)));
    let kept = at.map(|at| at..=at);
    let (_, scroll) = app.spaces.scrolls_mut();
    let mut first = scrolled(*scroll, kept, visible, total);
    // The heading of the group goes with its first task.
    if first > 0 && at == Some(first) && matches!(rows[first - 1], Row::Heading(..)) {
        first -= 1;
    }
    *scroll = first;

    let selected = selected.filter(|_| !has_keys);
    let on_the_board = app.spaces.on_the_board();
    let tasks = on_the_board.iter().flat_map(|space| space.live.tasks());
    let widths = widths(tasks, app.clock);
    let name_width = project_width(&app.spaces, area.width);
    let mut lines = area.rows();
    for (row, mut line) in rows.iter().skip(first).take(visible).zip(&mut lines) {
        match *row {
            Row::Heading(group, count) => {
                line.take_left(1);
                ui.put_next(&mut line, group.title(), theme.bold(group.hue()));
                line.take_left(1);
                ui.put(line, &count.to_string(), dim);
            }
            Row::Task(card) => {
                let Some((space, overview)) = app.spaces.find(card) else {
                    continue;
                };
                ui.hits.push((line, Does::Task(card)));
                let relations = related(space, overview, selected);
                let named = (overview, (space.label.as_str(), name_width));
                let chosen = selected == Some(card);
                task_row(ui, line, named, chosen, relations, widths, app.now());
            }
        }
    }
    if visible < total
        && let Some(mut line) = lines.next()
    {
        let tasks = |rows: &[Row]| {
            let tasks = rows.iter().filter(|row| matches!(row, Row::Task(_)));
            tasks.count()
        };
        let (above, below) = (tasks(&rows[..first]), tasks(&rows[first + visible..]));
        line.take_left(1);
        ui.put(line, &more(above, below), dim);
    }
}

/// How wide the longest number and the longest age of `tasks` are.
pub(crate) fn widths<'a>(tasks: impl Iterator<Item = &'a Task>, now: SystemTime) -> (usize, usize) {
    tasks.fold((1, 2), |(id, longest), overview| {
        let number = width(&overview.id.to_string());
        let age = width(&age(overview.state_since, now));
        (id.max(number), longest.max(age))
    })
}

/// How wide the names of the projects are in a list of tasks that is `width` columns wide, or
/// 0 if all of them are of one project.
pub(crate) fn project_width(spaces: &Spaces, width: u16) -> u16 {
    let group = spaces.shown_group().map(|_| spaces.on_the_board());
    let names = group.into_iter().flatten().map(|it| columns(&it.label));
    names.max().unwrap_or(0).min(width / 6)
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

/// A task in the list, with the name of its project in a column of this width, if it has one.
fn task_row(
    ui: &mut Ui<'_>,
    area: Rect,
    (overview, (project, name_width)): (&Task, (&str, u16)),
    chosen: bool,
    relations: Relations,
    (id_width, age_width): (usize, usize),
    now: Now<'_>,
) {
    let theme = ui.theme();
    let Standing { mark, hue, .. } = Standing::of(overview);
    let dim = theme.fg(Hue::Dim);
    let whole = usize::from(area.width);
    // Where the title begins.
    let names = if name_width > 0 { 3 + name_width } else { 0 };
    let start = 5 + id_width.max(3) + usize::from(names);
    let mut rest = area;
    ui.row_ground(area, chosen);
    // A task before or after the selected one says that in place of its age.
    let (age, age_style) = match relations.side {
        Some(side) => (side.word().to_owned(), theme.bold(Hue::Blue)),
        None => (age(overview.state_since, now.at), dim),
    };
    let age = format!("{age:>age_width$} ");
    if whole >= start + width(&age) + 5 {
        ui.put(rest.take_right(columns(&age)), &age, age_style);
    }
    let room = usize::from(rest.width).saturating_sub(start);
    let title_width = if room >= 30 {
        (whole * 52 / 100).saturating_sub(start)
    } else {
        room
    };
    let mut left = rest.take_left(u16::try_from(start + title_width).unwrap_or(u16::MAX));

    left.take_left(1);
    if chosen {
        ui.put(left, "▌", theme.fg(hue));
    }
    left.take_left(1);
    let mark = ui.look.motion.symbol(mark);
    ui.put_next(&mut left, mark, theme.bold(hue));
    left.take_left(1);
    let id = format!("{:>id_width$}", overview.id);
    ui.put_next(&mut left, &id, dim);
    // Without a name, it has no room, so nothing of it is drawn.
    ui.put(left.take_left(names), &format!(" · {project}"), dim);
    // The issue takes its room from the title of its row alone, so that the others
    // stay where they are. A line separates the two numbers, as on a card.
    let issue = overview.issue.as_ref();
    let ways = issue.map(|issue| {
        let short = format!("#{}", issue.number);
        [
            overview.by_label.then(|| format!("sync {short}")),
            Some(short),
        ]
    });
    let mut ways = ways.into_iter().flatten().flatten();
    let with_issue = ways.find(|it| 4 + width(it) + TITLE_BESIDE_ISSUE <= left.width.into());
    if let Some(issue) = with_issue {
        left.take_left(1);
        ui.put_next(&mut left, "─", theme.fg(Hue::Line));
        left.take_left(1);
        let to = Numbered::issue_of(overview);
        ui.put_linked(&mut left, &issue, dim, to.as_ref());
        left.take_left(1);
    } else {
        // A short number leaves its room empty.
        left.take_left(if id_width < 3 { 4 - columns(&id) } else { 1 });
    }
    let [title_style, reason_style] = text_styles(theme, overview, chosen);
    ui.put(left, title(overview), title_style);
    let mut right = rest.inset();
    let notes = relations.notes(overview);
    let reason = with_notes(notes, right.width.into(), |room| {
        fit_reason(overview, now, room, true)
    });
    let to = Numbered::in_reason(overview);
    ui.put_linked(&mut right, &reason, reason_style, to.as_ref());
}

/// What can be done on the board.
fn buttons_of(app: &App, board: &Board<Card>) -> Vec<Button> {
    let mut all = vec![Button::new(KeyCode::Char(' '), "space", "keys")];
    if !board.is_empty() {
        all.push(Button::new(KeyCode::Enter, "enter", "open"));
    }
    let searches = app.search.is_some();
    if searches {
        // In 80 columns the actions can take the rest of the row.
        all.push(Button::new(KeyCode::Char('n'), "n", "next match"));
    }
    if let Some(overview) = app.spaces.shown().selected_task() {
        let actions = Action::offered(overview);
        let talk = talk::button(overview);
        all.extend(talk::buttons_with(talk, overview, &actions));
    }
    if !searches {
        all.push(Button::new(KeyCode::Char('n'), "n", "new"));
    }
    if !board.is_empty() {
        all.push(Button::new(KeyCode::Char('o'), "o", "task"));
    }
    all
}

/// Draws what is said above the `last` row, from `left` cells in, or the field in
/// it. Returns where the cursor belongs, if a field is open.
fn bottom(app: &mut App, ui: &mut Ui<'_>, last: Rect, left: u16) -> Option<(u16, u16)> {
    let theme = app.theme;
    let canvas = &mut ui.canvas;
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
mod tests;
