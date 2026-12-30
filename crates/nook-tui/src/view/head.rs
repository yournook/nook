//! The first row: the project, and how many tasks there are of each kind.

use nook_protocol::board::{Board, Group};

use crate::app::{App, Link};
use crate::parts::{Button, columns};
use crate::project_group::Card;
use crate::theme::Hue;
use crate::ui::{Area as _, Does, Ui};
use crate::ui_settings::KeyAction;

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

/// A number of the first row.
pub(super) struct Count {
    text: String,
    style: Style,
    /// Whether its background goes on for a cell at each side.
    is_filled: bool,
    /// What a click on it does.
    does: Option<Does>,
}

/// The numbers of the first row, with the most important one first.
pub(super) fn counts(app: &App, board: &Board<Card>) -> Vec<Count> {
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
            does: Some(Does::Action(KeyAction::Closed)),
            ..count(format!("{} closed", board.closed))
        });
    }
    all
}

/// The most columns of the name of the project that the numbers of the first row leave to it,
/// if the row names another machine too.
const PROJECT_KEEPS: u16 = 12;

/// The first row.
pub(super) fn head(app: &App, board: &Board<Card>, ui: &mut Ui<'_>, row: Rect) {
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

    let help = Button::of(&app.keys(), KeyAction::Help, "help");
    let help_width = help.width() + 1;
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
        ui.buttons(rest, &[help]);
    }
}
