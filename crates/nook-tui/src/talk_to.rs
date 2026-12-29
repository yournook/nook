//! Who `i` talks to on the board: it waits for one more key, and the last row names them.

use nook_core::project::ProjectName;
use nook_core::protocol::{GroupId, LeadKey};
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;

use crate::app::{App, Bottom};
use crate::input::LETTER_HINT;
use crate::parts::Button;
use crate::project_group::{Card, Entry};
use crate::text::{fit, width};
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};

/// What is before the names.
const ASKS: &str = " talk to ";

/// Who is there to talk to, since `i` was pressed. What is chosen on the board can change
/// meanwhile, but the keys stay with those that the row names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TalkTo {
    /// The task that was chosen.
    card: Option<Card>,
    /// The project of that task, or the one whose board is shown.
    project: Option<ProjectName>,
    /// The group of that project, or the one whose board is shown.
    group: Option<GroupId>,
}

impl Bottom {
    /// Whether the last row waits for what the user types there, so that nothing else may take
    /// its place.
    pub(crate) fn asks(&self) -> bool {
        matches!(self, Self::Find(_) | Self::Command(_) | Self::TalkTo(_))
    }
}

/// How many of `room` columns each of two names gets, of which the first one takes `first`
/// columns and the second one `second`. A short one leaves its room to the other.
fn share(first: usize, second: usize, room: usize) -> (usize, usize) {
    let half = room / 2;
    let of_first = first.min(half.max(room.saturating_sub(second)));
    (of_first, second.min(room - of_first))
}

impl App {
    /// `i` on the board asks who it is for.
    pub(crate) fn ask_who_to_talk_to(&mut self) {
        let card = self.spaces.selected();
        let shown = self.spaces.shown_group().map(|group| group.id.clone());
        let project = match (card, &shown) {
            // Without a task, no project of the group is chosen.
            (None, Some(_)) => None,
            (Some(card), _) => { self.spaces.find(card) }.map(|(space, _)| space.project.clone()),
            (None, None) => Some(self.spaces.shown().project.clone()),
        };
        let of_project = project.as_ref().and_then(|it| self.spaces.group_of(it));
        let group = shown.or_else(|| of_project.map(|group| group.id.clone()));
        self.bottom = Bottom::TalkTo(TalkTo {
            card,
            project,
            group,
        });
    }

    /// Does what `key` does after `i`. One that names nobody only takes the question back.
    pub(crate) fn talk_to_key(&mut self, to: TalkTo, key: KeyEvent) {
        match (key.code, to) {
            (
                KeyCode::Char('t'),
                TalkTo {
                    card: Some(card), ..
                },
            ) => {
                if self.spaces.find(card).is_some() {
                    self.choose(card);
                    self.talk_to_current();
                } else {
                    self.bottom = Bottom::Wrong(format!("Task {} is gone.", card.task));
                }
            }
            (
                KeyCode::Char('p'),
                TalkTo {
                    project: Some(project),
                    ..
                },
            ) => self.open_lead(LeadKey::Project(project)),
            (
                KeyCode::Char('g'),
                TalkTo {
                    group: Some(group), ..
                },
            ) => self.open_lead(LeadKey::Group(group)),
            (KeyCode::Char(char), _) if !char.is_ascii() => {
                self.bottom = Bottom::Wrong(LETTER_HINT.to_owned());
            }
            _ => {}
        }
    }

    /// What is called by `entry`: the label of a project or the name of a group, if it is there.
    pub(crate) fn name_of(&self, entry: &Entry) -> Option<String> {
        match entry {
            Entry::Project(project) => {
                { self.spaces.by_project(project) }.map(|space| space.label.clone())
            }
            Entry::Group(id) => self.spaces.group(id).map(|group| group.name.to_string()),
        }
    }

    /// Who can be talked to, in `room` columns. `esc` always has its place.
    fn buttons_to_talk(&self, to: &TalkTo, room: u16) -> Vec<Button> {
        let task = to.card.map(|card| {
            let name = format!("task {}", card.task);
            Button::new(KeyCode::Char('t'), "t", name)
        });
        let cancel = Button::new(KeyCode::Esc, "esc", "cancel");
        let project = to.project.clone().map(Entry::Project);
        let group = to.group.clone().map(Entry::Group);
        let names = [project, group].map(|entry| self.name_of(&entry?));
        let lead = |key, label, name: &str| {
            Button::new(KeyCode::Char(key), label, format!("lead of {name}"))
        };
        // Each has an empty cell after it.
        let mut taken = { task.iter().chain([&cancel]) }
            .map(|button| usize::from(button.width()) + 1)
            .sum::<usize>();
        let around = usize::from(lead('p', "p", "").width()) + 1;
        taken += around * names.iter().flatten().count();
        let widths = [&names[0], &names[1]].map(|name| name.as_deref().map_or(0, width));
        let rooms = share(
            widths[0],
            widths[1],
            usize::from(room).saturating_sub(taken),
        );
        let mut all = Vec::from_iter(task);
        if let Some(name) = &names[0] {
            all.push(lead('p', "p", &fit(name, rooms.0)));
        }
        if let Some(name) = &names[1] {
            all.push(lead('g', "g", &fit(name, rooms.1)));
        }
        all.push(cancel);
        all
    }

    /// Draws in `row` who can be talked to.
    pub(crate) fn draw_who_to_talk_to(&self, to: &TalkTo, ui: &mut Ui<'_>, mut row: Rect) {
        ui.fill(row, Hue::Panel);
        // A click beside the names takes the question back.
        ui.hits.push((row, Does::Nothing));
        let style = ui.theme().fg(Hue::Dim);
        ui.put_next(&mut row, ASKS, style);
        row.take_left(1);
        // The empty cell after the last one can hang over the edge.
        let all = self.buttons_to_talk(to, row.width + 1);
        ui.buttons(row, &all);
    }
}

/// The entry of the list that has `lead`.
pub(crate) fn entry_of(lead: &LeadKey) -> Entry {
    match lead {
        LeadKey::Project(project) => Entry::Project(project.clone()),
        LeadKey::Group(id) => Entry::Group(id.clone()),
    }
}

/// Whose lead `entry` has.
pub(crate) fn lead_of(entry: Entry) -> LeadKey {
    match entry {
        Entry::Project(project) => LeadKey::Project(project),
        Entry::Group(id) => LeadKey::Group(id),
    }
}

#[cfg(test)]
mod tests;
