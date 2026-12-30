//! The board: a column for each group of tasks.

use nook_protocol::board::{Board, Group};
use nook_protocol::task::Task;

use crate::app::App;
use crate::card::{self, CARD_HEIGHT};
use crate::parts::{columns, scrolled};
use crate::project_group::Card;
use crate::relations::Relations;
use crate::space::Space;
use crate::theme::Hue;
use crate::ui::{Area as _, Does, Ui};

use ratatui::layout::Rect;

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

/// The widths of the four columns. An empty column of queued tasks folds. Nothing else
/// that is in the columns counts, so that they do not jump when a task moves.
pub(super) fn column_widths(total: u16, folded: bool) -> [u16; 4] {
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

pub(super) fn board_of(app: &mut App, board: &Board<Card>, ui: &mut Ui<'_>, mut area: Rect) {
    let folded = board.column(Group::Queued).is_empty();
    let widths = column_widths(area.width, folded);
    area.take_top(2);
    area.take_bottom(ui.last_rows());
    for (group, width) in Group::COLUMNS.into_iter().zip(widths) {
        draw_column(app, board.column(group), group, ui, area.take_left(width));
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

    let heading = theme.bold(Hue::of(group));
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
    let style = theme.fg(Hue::of(group));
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
pub(super) fn related(space: &Space, overview: &Task, selected: Option<Card>) -> Relations {
    let selected = selected.filter(|card| card.space == space.number);
    let selected = selected.and_then(|card| space.live.task(card.task));
    Relations::of(overview, selected, &space.live)
}
