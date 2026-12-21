//! What a click or the wheel does at each place of the screen.

use nook_core::project::ProjectName;
use nook_core::task::TaskId;
use ratatui::crossterm::event::KeyEvent;
use ratatui::layout::{Position, Rect};

use crate::app::Group;
use crate::details::Pane;
use crate::form_view::FormHits;
use crate::help::HelpHits;
use crate::number::{NumberDialogHits, Numbered};
use crate::project_form_view::ProjectFormHits;
use crate::select::Place;

/// What a place on the screen is there for. A click does it, and the wheel moves what is
/// there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Does {
    /// Nothing, and it covers what is behind it.
    Nothing,
    /// Closes the window that is open.
    Close,
    /// The same as this key.
    Key(KeyEvent),
    /// Shows a pull request or an issue.
    Number(Numbered),
    /// Gives the keys to the list of projects, which is opened if it was hidden.
    OpenProjects,
    /// The list of projects.
    Projects,
    /// Shows a project.
    Project(ProjectName),
    AddProject,
    /// Chooses a task, or opens the one that is chosen.
    Task(TaskId),
    /// A column of the board.
    Column(Group),
    /// The board as one list.
    List,
    /// Chooses the item at this place in the list of the details.
    Item(usize),
    /// Gives a part of the details the keys.
    Pane(Pane),
    /// Gives the changes beside a conversation the keys.
    Changes,
    /// A text that can be selected, or the terminal of an agent.
    Text(Place),
    /// A dialog, which knows itself where its parts are. It has the whole screen.
    Dialog,
}

impl Does {
    /// Whether the wheel is for what is behind it.
    fn lets_the_wheel_through(&self) -> bool {
        matches!(
            self,
            Self::Key(_)
                | Self::Number(_)
                | Self::OpenProjects
                | Self::Project(_)
                | Self::AddProject
                | Self::Task(_)
                | Self::Item(_)
        )
    }
}

/// Where things were drawn the last time, for the mouse.
#[derive(Debug, Default)]
pub(crate) struct Hits {
    /// The places in the order in which they were drawn: one covers those before it.
    pub(crate) places: Vec<(Rect, Does)>,
    /// The dialog that asks before something is done, if one is open.
    pub(crate) form: Option<FormHits>,
    /// The dialog about a project, if one is open.
    pub(crate) project_form: Option<ProjectFormHits>,
    /// The list of what can be done, if it is open: its frame, and the rows that
    /// can be chosen, with their places among all of them.
    pub(crate) menu: Option<(Rect, Vec<(Rect, usize)>)>,
    /// The help, if it is open.
    pub(crate) help: Option<HelpHits>,
    /// The dialog about a pull request or an issue, if it is open.
    pub(crate) number: Option<NumberDialogHits>,
}

impl Hits {
    /// The place at `position` that is above the others there. For the wheel, that is the
    /// uppermost one that it moves.
    pub(crate) fn at(&self, position: Position, is_wheel: bool) -> Option<&(Rect, Does)> {
        let mut from_above = self.places.iter().rev();
        from_above.find(|(area, does)| {
            area.contains(position) && !(is_wheel && does.lets_the_wheel_through())
        })
    }

    /// Where the text `place` was drawn, if it was.
    pub(crate) fn text(&self, place: Place) -> Option<Rect> {
        let mut places = self.places.iter();
        let text = places.find(|(_, does)| *does == Does::Text(place));
        text.map(|(area, _)| *area)
    }

    /// The text at `position` that can be selected, with its area. The empty column at each
    /// side belongs to it, but not to the terminal of an agent.
    pub(crate) fn text_at(&self, position: Position) -> Option<(Rect, Place)> {
        let mut from_above = self.places.iter().rev();
        from_above.find_map(|&(area, ref does)| match does {
            Does::Text(place) => {
                let beside = u16::from(*place != Place::Agent);
                let with_sides = Rect {
                    x: area.x.saturating_sub(beside),
                    width: area.width + 2 * beside,
                    ..area
                };
                with_sides
                    .contains(position)
                    .then_some(Some((area, *place)))
            }
            // The changes can cover the terminal.
            Does::Changes => area.contains(position).then_some(None),
            _ => None,
        })?
    }
}

/// What tests ask for.
#[cfg(test)]
impl Hits {
    /// The places that nothing covers, with what `what` gives for them.
    fn seen<T>(&self, what: impl Fn(&Does) -> Option<T>) -> Vec<(Rect, T)> {
        let covers = |does: &Does| {
            use Does::{Close, Dialog, Nothing, Projects};
            matches!(does, Nothing | Close | Projects | Dialog)
        };
        let places = self.places.iter().enumerate();
        let places = places.filter_map(|(at, (area, does))| {
            let mut above = self.places[at + 1..].iter();
            let is_covered =
                above.any(|(other, does)| covers(does) && other.contains(area.as_position()));
            what(does).filter(|_| !is_covered).map(|it| (*area, it))
        });
        places.collect()
    }

    pub(crate) fn buttons(&self) -> Vec<(Rect, KeyEvent)> {
        self.seen(|does| match does {
            Does::Key(key) => Some(*key),
            _ => None,
        })
    }

    /// The button with `key`, if there is one.
    pub(crate) fn button(&self, key: impl Into<KeyEvent>) -> Option<Rect> {
        let key = key.into();
        self.place(&Does::Key(key))
    }

    pub(crate) fn numbers(&self) -> Vec<(Rect, Numbered)> {
        self.seen(|does| match does {
            Does::Number(number) => Some(number.clone()),
            _ => None,
        })
    }

    pub(crate) fn tasks(&self) -> Vec<(Rect, TaskId)> {
        self.seen(|does| match does {
            Does::Task(id) => Some(*id),
            _ => None,
        })
    }

    /// The first place that does this, and that nothing covers.
    pub(crate) fn place(&self, wanted: &Does) -> Option<Rect> {
        let all = self.seen(|does| (does == wanted).then_some(()));
        all.first().map(|(area, ())| *area)
    }

    /// The frame and the cross of the window that is above the others.
    pub(crate) fn window(&self) -> (Rect, Rect) {
        let last = |wanted: &Does| {
            let mut from_above = self.places.iter().rev();
            from_above.find(|(_, does)| does == wanted).unwrap().0
        };
        (last(&Does::Nothing), last(&Does::Close))
    }
}
