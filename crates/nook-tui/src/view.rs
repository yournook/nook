//! Drawing the whole screen: the first row, the board or the list, and the last
//! rows.

use std::time::{Duration, SystemTime};

use nook_protocol::board::{Board, Group};

use crate::app::{App, Layout, Link};
use crate::canvas::Canvas;
use crate::form_view::{self, centered};
use crate::keys::fill;
use crate::motion::{Mark, Motion};
use crate::parts::{Button, Look, columns};
use crate::project_group::Card;
use crate::projects::{DOCK_WIDTH, LIST_WIDTH};
use crate::text::fit;
use crate::theme::{BEHIND_A_TASK, BESIDE_THE_LIST, Hue};
use crate::ui::{Area as _, Does, Hits, Ui};
use crate::ui_settings::KeyAction;
use crate::{
    agree_view, closed, dialog, help_view, lead_view, menu, new_project_view, notice,
    project_form_view, projects_view, talk_view, usage,
};

use ratatui::Frame;
use ratatui::layout::Rect;

mod board;
mod bottom;
mod head;
pub(crate) mod list;

use board::board_of;
use bottom::{bottom, foot_of, usage_below};
use head::head;
use list::list;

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
    let is_covered = app.details.is_some() || app.closed.is_some() || app.lead.is_some();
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
    let field_is_open = app.bottom.asks();
    if field_is_open {
        // In an open field, their keys would be letters.
        ui.hits
            .retain(|(_, does)| !matches!(does, Does::Key(_) | Does::Action(_)));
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
        if app.lead.is_some() {
            if let Some(drawn) = lead_view::draw(app, &mut ui, area) {
                (last, in_the_terminal) = (drawn.last, drawn.cursor);
            }
        } else if app.details.is_none() {
            last = closed::draw(app, &mut ui, area).unwrap_or(last);
        } else if app.talk.is_some() {
            if let Some(drawn) = talk_view::draw(app, &mut ui, area) {
                (last, in_the_terminal) = (drawn.last, drawn.cursor);
            }
        } else {
            last = dialog::draw(app, &mut ui, area).unwrap_or(last);
        }
        // It is below what is open, and stays readable and can be clicked.
        usage_below(app, &mut ui, area.row(area.height.saturating_sub(1)));
    }
    // What is said about the board does not cover the list that stands beside it.
    let said = if shows_list && !is_covered {
        LIST_WIDTH
    } else {
        0
    };
    let mut second = area.row(1);
    second.take_left(said);
    notice::draw(app, &mut ui, second);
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
    below.take_top(u16::from(app.machine().name().is_some()));
    let cursor = form_view::draw(app, ui, below);
    let cursor = cursor.or(project_form_view::draw(app, ui, below));
    new_project_view::draw(app, ui, below);
    menu::draw(app, ui, below);
    help_view::draw(app, ui, area);
    agree_view::draw(app, ui, area);
    // It can be over a dialog that asks before something is done.
    cursor.or(in_the_usage)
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

/// One line in the middle of a board without a task.
fn empty(app: &App, ui: &mut Ui<'_>, area: Rect) {
    let has_projects = !app.spaces.is_empty();
    let link = &app.spaces.shown().link;
    let connecting = app.machine().connecting();
    let adds = fill(&app.keys(), "No projects yet. <add_project> adds one.");
    let text = match link {
        _ if !has_projects => &adds,
        Link::Connecting => &connecting,
        Link::Live => "No open tasks.",
        Link::Lost(_) | Link::Refused(_) | Link::OtherVersion => return,
    };
    let text = fit(text, usize::from(area.width).saturating_sub(2));
    let middle = area.height / 2;
    let row = centered(area.row(middle), columns(&text), 1);
    ui.put(row, &text, ui.theme().bold(Hue::Text));
    if *link == Link::Live && has_projects && middle + 4 < area.height {
        let button = Button::of(app.settings.keys(), KeyAction::New, "New task");
        let width = button.width().min(area.width);
        ui.buttons(centered(area.row(middle + 2), width, 1), &[button]);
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

#[cfg(test)]
mod tests;
