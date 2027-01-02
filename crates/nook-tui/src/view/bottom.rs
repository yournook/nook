use nook_protocol::board::Board;
use nook_words::say;

use super::list::buttons_of;
use crate::app::{App, Bottom, LeaveKey};
use crate::input::Top;
use crate::keys::name;
use crate::project_group::Card;
use crate::projects::LIST_WIDTH;
use crate::theme::Hue;
use crate::ui::{Area as _, Ui};
use crate::{projects_view, usage};
use nook_client::ui_settings::KeyAction;

use ratatui::layout::Rect;

/// The place of the usage at the right does not depend on the buttons. Without hints, only the
/// usage is there, while nothing is said in the row.
pub(super) fn foot_of(app: &App, board: &Board<Card>, ui: &mut Ui<'_>, last: Rect) {
    if !ui.look.has_hints {
        if app.bottom == Bottom::Keys {
            usage_below(app, ui, last);
        }
        return;
    }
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

pub(super) fn usage_below(app: &App, ui: &mut Ui<'_>, mut last: Rect) {
    if !ui.look.has_hints && app.shows_the_list() {
        last.take_left(LIST_WIDTH);
    }
    usage::on_the_board(app, ui, &mut last);
}

/// From `left` cells in. Without hints, what is said is in the last row too. Returns where the
/// cursor belongs, if a field is open.
pub(super) fn bottom(
    app: &mut App,
    ui: &mut Ui<'_>,
    mut last: Rect,
    left: u16,
) -> Option<(u16, u16)> {
    let (theme, keys) = (app.theme, app.keys());
    let above = ui.last_rows() - 1;
    if let Bottom::Waits(first) = &app.bottom {
        // What is above everything has the keys then.
        if app.top() == Top::Waits {
            if above == 0 {
                last.take_left(left);
            }
            app.draw_what_follows(first, ui, last);
        }
        return None;
    }
    // What goes away on its own is not where what stays is.
    let at_the_right = matches!(app.bottom, Bottom::Done { .. });
    let mut say = |text: &str, hue| {
        if last.y > 0 {
            let mut row = last;
            row.y -= above;
            row.take_left(left);
            ui.fill(row, Hue::Ground);
            if at_the_right {
                ui.put_last(&mut row.inset(), text, theme.bold(hue));
            } else {
                ui.put(row.inset(), text, theme.bold(hue));
            }
        }
    };
    let (prefix, field) = match &mut app.bottom {
        Bottom::Keys | Bottom::Waits(_) => return None,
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
                LeaveKey::Q => name(&keys, KeyAction::Leave),
                LeaveKey::CtrlC => "ctrl+c".to_owned(),
            };
            let question = say!(
                "Press {key} again to leave nook. The tasks keep running.",
                key = name
            );
            say(&question, Hue::Yellow);
            return None;
        }
        Bottom::Find(field) => ("/", field),
        Bottom::Command(field) => (":", field),
    };
    if above == 0 {
        last.take_left(left);
    }
    ui.fill(last, Hue::Surface);
    last.take_left(1);
    ui.put_next(&mut last, prefix, theme.bold(Hue::Yellow));
    field.draw(&mut ui.canvas, last, &theme)
}
