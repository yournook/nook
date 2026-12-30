//! Who can be talked to from the board. `talk` waits there for [one more key](crate::second_key),
//! and the last row names them.

use nook_core::project::ProjectName;
use nook_core::protocol::{GroupId, LeadKey};
use nook_core::ui_settings::{KeyAction, Screen};

use crate::app::{App, Bottom};
use crate::keys::Press;
use crate::parts::Button;
use crate::project_group::{Card, Entry};
use crate::text::{fit, width};

/// Who is there to talk to, since the first key was pressed. What is chosen on the board can change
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

impl TalkTo {
    /// Whether the one that `action` talks to is one of `to`. `None` if it is another action.
    pub(crate) fn has(to: Option<&Self>, action: KeyAction) -> Option<bool> {
        Some(match action {
            KeyAction::TalkToTask => to.is_some_and(|to| to.card.is_some()),
            KeyAction::TalkToProject => to.is_some_and(|to| to.project.is_some()),
            KeyAction::TalkToGroup => to.is_some_and(|to| to.group.is_some()),
            _ => return None,
        })
    }
}

impl Bottom {
    /// Whether the last row waits for what the user types there, so that nothing else may take
    /// its place.
    pub(crate) fn asks(&self) -> bool {
        self.has_field() || matches!(self, Self::Waits(_))
    }

    /// Whether the user writes text there. A field closes with what it is for. A first key goes on
    /// waiting then, so that the second one does not do something else alone.
    pub(crate) fn has_field(&self) -> bool {
        matches!(self, Self::Find(_) | Self::Command(_))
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
    /// Who can be talked to from the board now.
    pub(crate) fn who_is_there(&self) -> TalkTo {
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
        TalkTo {
            card,
            project,
            group,
        }
    }

    /// Does `action`, which is one of the three that talk to one of `to`. Says so if that is
    /// nobody.
    pub(crate) fn talk_to(&mut self, to: TalkTo, action: KeyAction) {
        let nobody = match (action, to) {
            (
                KeyAction::TalkToProject,
                TalkTo {
                    project: Some(project),
                    ..
                },
            ) => return self.open_lead(LeadKey::Project(project)),
            (
                KeyAction::TalkToGroup,
                TalkTo {
                    group: Some(group), ..
                },
            ) => return self.open_lead(LeadKey::Group(group)),
            (KeyAction::TalkToProject, _) => "No project is chosen here.".to_owned(),
            (KeyAction::TalkToGroup, _) => "This project is in no group.".to_owned(),
            (
                _,
                TalkTo {
                    card: Some(card), ..
                },
            ) => {
                if self.spaces.find(card).is_some() {
                    self.choose(card);
                    return self.talk_to_current();
                }
                format!("Task {} is gone.", card.task)
            }
            _ => "There is no task here.".to_owned(),
        };
        self.bottom = Bottom::Wrong(nobody);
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

    /// The entries of the list of keys for who can be talked to from the board and not with a key
    /// after `talk`, which has an entry of its own: what does it, and its name.
    pub(crate) fn talks_without_asking(&self) -> Vec<(KeyAction, String)> {
        let keys = self.settings.keys();
        let after = { keys.of(KeyAction::Talk).iter() }
            .flat_map(|talk| self.after(Screen::Board, talk.first))
            .map(|(_, action)| action)
            .collect::<Vec<_>>();
        let to = self.who_is_there();
        let task = to.card.map(|card| format!("task {}", card.task));
        let [project, group] = self.leads_of(&to);
        let lead = |name: String| format!("the lead of {name}");
        let all = [
            (KeyAction::TalkToTask, task),
            (KeyAction::TalkToProject, project.map(lead)),
            (KeyAction::TalkToGroup, group.map(lead)),
        ];
        { all.into_iter() }
            .filter(|(action, _)| !after.contains(action))
            .filter_map(|(action, whom)| Some((action, format!("talk to {}", whom?))))
            .collect()
    }

    /// The names of the project and of the group of `to`.
    fn leads_of(&self, to: &TalkTo) -> [Option<String>; 2] {
        let project = to.project.clone().map(Entry::Project);
        let group = to.group.clone().map(Entry::Group);
        [project, group].map(|entry| self.name_of(&entry?))
    }

    /// Who of `to` can be talked to, in `room` columns beside the button `cancel`. `label` gives the
    /// key of each that has one now. Those without one are there only if `has_all`.
    pub(crate) fn buttons_to_talk(
        &self,
        to: &TalkTo,
        has_all: bool,
        label: impl Fn(KeyAction) -> Option<String>,
        room: u16,
        cancel: &Button,
    ) -> Vec<Button> {
        let button = |action, name: String| {
            let label = label(action).or_else(|| has_all.then(String::new))?;
            Some(Button::new(Press::Do(action), label, name))
        };
        let lead = |action, name: &str| button(action, format!("lead of {name}"));
        let task = to.card.map(|card| format!("task {}", card.task));
        let task = task.and_then(|name| button(KeyAction::TalkToTask, name));
        let [project, group] = self.leads_of(to);
        let names = [
            (KeyAction::TalkToProject, project),
            (KeyAction::TalkToGroup, group),
        ]
        .map(|(action, name)| Some((action, name?, lead(action, "")?)));
        // Each has an empty cell after it.
        let around = names.iter().flatten().map(|(.., empty)| empty);
        let taken = { task.iter().chain([cancel]).chain(around) }
            .map(|button| usize::from(button.width()) + 1)
            .sum::<usize>();
        let widths = [&names[0], &names[1]].map(|it| it.as_ref().map_or(0, |it| width(&it.1)));
        let rooms = share(
            widths[0],
            widths[1],
            usize::from(room).saturating_sub(taken),
        );
        let mut all = Vec::from_iter(task);
        for (it, room) in names.iter().zip([rooms.0, rooms.1]) {
            all.extend(
                it.as_ref()
                    .and_then(|(action, name, _)| lead(*action, &fit(name, room))),
            );
        }
        all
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
