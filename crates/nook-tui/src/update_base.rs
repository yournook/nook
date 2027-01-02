//! How far the base branch here is behind GitHub, in the first row, and the key that updates it.

use std::iter;
use std::time::SystemTime;

use nook_client::text::{behind, one_line};
use nook_client::ui_settings::KeyAction;
use nook_protocol::base::BaseStatus;
use nook_protocol::open_terminal::TerminalOf;
use nook_protocol::protocol::{Request, Response};
use nook_words::{said_by_daemon, say};

use crate::app::{App, Bottom};
use crate::asker::{Ask, Got, Then};
use crate::console::ShellOf;
use crate::machine::ProjectKey;
use crate::parts::columns;
use crate::space::Space;
use crate::theme::Hue;
use crate::ui::{Area as _, Does, Ui};

use ratatui::layout::Rect;

/// So much is empty before the line, and after it.
const GAP: u16 = 2;

const UPDATES: Does = Does::Action(KeyAction::UpdateBase);

/// At the right of `rest`, if it fits there.
pub(crate) fn line(app: &App, ui: &mut Ui<'_>, rest: &mut Rect) {
    let space = app.space_to_update();
    let Some(behind) = space
        .live
        .base()
        .and_then(|it| behind(it, SystemTime::now()))
    else {
        return;
    };
    let behind = one_line(&behind);
    let text = app.names(space).map_or_else(
        || behind.clone(),
        |project| format!("{}: {behind}", one_line(&project)),
    );
    let width = columns(&text);
    if width + 2 * GAP > rest.width || app.bottom.asks() {
        return;
    }
    let mut place = rest.take_right(width + GAP);
    place.take_right(GAP);
    let style = if ui.look.is_over(place) {
        ui.theme().bold(Hue::Blue)
    } else {
        ui.theme().fg(Hue::Blue)
    };
    ui.put(place, &text, style);
    ui.hits.push((place, UPDATES));
}

/// Such as `Update main`.
pub(crate) fn name(base: Option<&BaseStatus>) -> String {
    base.map_or_else(
        || say!("Update the base branch").to_owned(),
        |base| one_line(&base.update()),
    )
}

impl App {
    /// The one that the first row tells about. On the board of a group, that is the first one that
    /// can be updated, then the first one that has diverged, or else the project of the chosen task.
    /// While the list of projects has the keys, it is the one that is chosen there.
    pub(crate) fn space_to_update(&self) -> &Space {
        if self.list_has_keys() {
            return self.spaces.shown();
        }
        let on_the_board = self.spaces.on_the_board();
        let first = |is: fn(&BaseStatus) -> bool| {
            let mut spaces = on_the_board.iter().copied();
            spaces.find(|space| space.live.base().is_some_and(is))
        };
        first(BaseStatus::can_update)
            .or_else(|| first(|base| base.behind().is_some()))
            .unwrap_or_else(|| self.spaces.shown())
    }

    pub(crate) fn update_base(&mut self) {
        if self.spaces.is_empty() {
            return;
        }
        let space = self.space_to_update();
        let (project, name) = (space.project.clone(), name(space.live.base()));
        self.tell_about(&project, Bottom::Message(format!("{name}…")));
        let request = Request::UpdateBase {
            project: project.name.clone(),
        };
        let machine = project.machine;
        let then = Then::BaseUpdated(project);
        self.asks.push(Ask::daemon(machine, request, then));
    }

    pub(crate) fn base_updated(&mut self, project: &ProjectKey, got: Result<Got, String>) {
        let said = match got {
            Ok(Got::Response(Response::BaseUpdated(updated))) => {
                Bottom::done(one_line(&updated.to_string()))
            }
            Ok(Got::Response(Response::BaseNotUpdated(refusal))) => {
                let why = one_line(&refusal.to_string());
                let helps = TerminalOf::to_help_after(&refusal, project.name.clone());
                let key = helps.and_then(|of| {
                    self.key_of_shell(&ShellOf {
                        project: project.clone(),
                        task: of.task,
                    })
                });
                let opens = key.map(|key| format!("{key} {}", say!("opens a terminal there.")));
                Bottom::Wrong(nook_words::sentences(iter::once(why).chain(opens)))
            }
            other => {
                let why = other.map_or_else(|why| why, Got::unexpected);
                Bottom::Wrong(say!(
                    "The base branch was not updated: {why}",
                    why = one_line(&said_by_daemon(&why))
                ))
            }
        };
        self.tell_about(project, said);
    }
}

#[cfg(test)]
mod tests;
