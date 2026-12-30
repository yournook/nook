//! The row under the first one: what somebody has to know about the projects of the board.

use std::time::Duration;

use nook_protocol::stop::Stop;

use crate::agree_view;
use crate::app::{App, Link};
use crate::keys::{in_the_list, name};
use crate::project_form::stop_sentence;
use crate::space::Space;
use crate::text::{fit, width};
use crate::theme::Hue;
use crate::ui::{Area, Ui};
use crate::ui_settings::KeyAction;

use ratatui::layout::Rect;

/// What the row is about.
enum Notice<'a> {
    /// The tasks of this project may be out of date.
    NoLink(&'a Space),
    /// The daemon has not answered for this long.
    Waits(Duration),
    Stop(&'a Space, &'a Stop),
    /// The issues that wait, or why they are not read.
    Issues,
}

/// The most important thing that there is to say. In a group, it is about the first project for which
/// it is so.
fn notice(app: &App) -> Option<Notice<'_>> {
    let spaces = app.spaces.on_the_board();
    let has_no_link = |space: &&&Space| !matches!(space.link, Link::Connecting | Link::Live);
    let no_link = { spaces.iter() }.find(has_no_link);
    let no_link = no_link.map(|space| Notice::NoLink(space));
    let stop = { spaces.iter() }.find_map(|space| Some(Notice::Stop(space, space.live.stop()?)));
    // What is open in place of the board is not about them.
    let issues = (app.shows_the_board() && agree_view::has_news(app)).then_some(Notice::Issues);
    { no_link.or(app.waits.map(Notice::Waits)) }
        .or(stop)
        .or(issues)
}

/// Whether the row says something.
pub(crate) fn is_there(app: &App) -> bool {
    notice(app).is_some()
}

/// Writes the notice into `row`, if there is one.
pub(crate) fn draw(app: &App, ui: &mut Ui<'_>, mut row: Rect) {
    let Some(notice) = notice(app) else {
        return;
    };
    let room = row.width.saturating_sub(2);
    let (notice, hue) = match notice {
        // The daemon is the same for all projects of a group.
        Notice::NoLink(space) => match &space.link {
            Link::Lost(reason) => (app.machine.lost(reason, row.width.into()), Hue::Red),
            Link::Refused(reason) => {
                let refused = app.machine.refused(reason);
                (named(app, space, &refused), Hue::Red)
            }
            _ => (app.machine.other_version_notice(), Hue::Red),
        },
        Notice::Waits(waits) => {
            let waits = waits.as_secs();
            let waits = format!("Waiting for the daemon to answer, for {waits} s now.");
            (waits, Hue::Yellow)
        }
        Notice::Stop(space, stop) => {
            let said = named(app, space, &stop_sentence(stop));
            (stopped(app, &said, room), Hue::Yellow)
        }
        Notice::Issues => return agree_view::line(app, ui, row),
    };
    ui.fill(row, Hue::Ground);
    row.take_left(1);
    ui.put(row, &notice, ui.theme().bold(hue));
}

/// What is `said` about the project of `space`, which the board of a group names.
fn named(app: &App, space: &Space, said: &str) -> String {
    let project = app.names(space);
    project.map_or_else(|| said.to_owned(), |label| format!("{label}: {said}"))
}

/// What is `said` about the stop of a project, cut so that the key that ends it is seen in `room`
/// columns, with what it does. On the board of a group, the project has to be chosen first, and on
/// that of one project, the key of the list is before it.
fn stopped(app: &App, said: &str, room: u16) -> String {
    let (action, does) = (KeyAction::StopProject, "starts it again.");
    let keys = app.settings.keys();
    let key = name(keys, action);
    let keys = if app.spaces.shown_group().is_some() {
        format!("Choose it in the list, and {key} {does}")
    } else if app.list_has_keys() {
        format!("{key} {does}")
    } else {
        in_the_list(keys, action, does)
    };
    let room = usize::from(room).saturating_sub(width(&keys) + 4);
    format!("■ {}. {keys}", fit(said, room))
}
