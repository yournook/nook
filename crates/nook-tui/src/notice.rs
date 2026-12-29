//! The rows under the first one: what somebody has to know about the projects of the board.

use std::time::Duration;

use nook_core::retry_stop::RetryStop;
use nook_core::stop::Stop;
use nook_core::ui_settings::KeyAction;
use ratatui::layout::Rect;

use crate::agree_view;
use crate::app::{App, Link};
use crate::keys::{in_the_list, name};
use crate::project_form::stop_sentence;
use crate::retry_stop;
use crate::space::Space;
use crate::text::{fit, width};
use crate::theme::Hue;
use crate::ui::{Area, Ui};

/// What one of the rows is about.
enum Notice<'a> {
    /// The tasks of this project may be out of date.
    NoLink(&'a Space),
    /// The daemon has not answered for this long.
    Waits(Duration),
    Stop(&'a Space, &'a Stop),
    RetryStop(&'a Space, RetryStop),
    /// How far the issues are read.
    Issues,
}

/// What the rows say, with the most important first. In a group, each is about the first project
/// for which it is so. The two stops are two things to decide, so both are said, and the one of
/// the retries takes no room from anything else.
fn all(app: &App) -> Vec<Notice<'_>> {
    let spaces = app.spaces.on_the_board();
    let has_no_link = |space: &&&Space| !matches!(space.link, Link::Connecting | Link::Live);
    if let Some(space) = spaces.iter().find(has_no_link) {
        return vec![Notice::NoLink(space)];
    }
    let stop = { spaces.iter() }.find_map(|space| Some(Notice::Stop(space, space.live.stop()?)));
    let retry_stop = { spaces.iter() }
        .find_map(|space| Some(Notice::RetryStop(space, space.live.retry_stop()?)));
    let first = app.waits.map(Notice::Waits).or(stop);
    let reads_issues = first.is_none() && app.space_with_issues().live.issues().is_some();
    let issues = reads_issues.then_some(Notice::Issues);
    { first.into_iter() }
        .chain(retry_stop)
        .chain(issues)
        .collect()
}

/// How many rows there are, which is two at most.
pub(crate) fn rows(app: &App) -> u16 {
    u16::try_from(all(app).len()).unwrap_or(u16::MAX)
}

/// Writes the notice at the place `at` into `row`, if there are so many.
pub(crate) fn draw(app: &App, ui: &mut Ui<'_>, mut row: Rect, at: usize) {
    let all = all(app);
    let Some(notice) = all.get(at) else {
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
            let ends = (KeyAction::StopProject, "starts it again.");
            let said = stopped(
                app,
                ("■", &said),
                ("Choose it in the list, and", ends),
                room,
            );
            (said, Hue::Yellow)
        }
        Notice::RetryStop(space, stop) => {
            let said = named(app, space, &retry_stop::sentence_of(*stop));
            let ends = (KeyAction::AllowRetries, "allows them again.");
            // Shorter than the other one, so that 80 columns still say what is stopped.
            let keys = ("In the list,", ends);
            let said = stopped(app, (retry_stop::MARK, &said), keys, room);
            (said, Hue::Yellow)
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

/// What is `said` after its `mark`, cut so that the key that ends the stop is seen in `room`
/// columns, with what it does. On the board of a group, where the project has to be chosen first,
/// something else is before it, and on that of one project the key of the list.
fn stopped(
    app: &App,
    (mark, said): (&str, &str),
    (in_a_group, (action, does)): (&str, (KeyAction, &str)),
    room: u16,
) -> String {
    let keys = app.settings.keys();
    let key = name(keys, action);
    let keys = if app.spaces.shown_group().is_some() {
        format!("{in_a_group} {key} {does}")
    } else if app.list_has_keys() {
        format!("{key} {does}")
    } else {
        in_the_list(keys, action, does)
    };
    let room = usize::from(room).saturating_sub(width(&keys) + 4);
    format!("{mark} {}. {keys}", fit(said, room))
}
