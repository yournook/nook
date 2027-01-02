//! Who can be talked to from the board. `talk` waits there for [one more key](crate::second_key).

use nook_words::say;

use crate::app::{App, Bottom};
use crate::keys::Press;
use crate::machine::{MachineGroup, ProjectKey};
use crate::parts::Button;
use crate::project_group::{Card, Entry};
use crate::text::{fit, width};
use nook_client::ui_settings::{KeyAction, Screen};

/// Who was there to talk to when the first key was pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TalkTo {
    card: Option<Card>,
    project: Option<ProjectKey>,
    /// The one on the screen, or that of the project on the screen.
    group: Option<MachineGroup>,
}

impl TalkTo {
    /// `None` if `action` does not talk to one.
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
    /// Whether the last row waits for the user, so that nothing else may take its place.
    pub(crate) fn asks(&self) -> bool {
        self.has_field() || matches!(self, Self::Waits(_))
    }

    /// A field closes with what it is for. A first key goes on waiting then, so that the second one
    /// does not do something else alone.
    pub(crate) fn has_field(&self) -> bool {
        matches!(self, Self::Find(_) | Self::Command(_))
    }
}

impl App {
    pub(crate) fn who_is_there(&self) -> TalkTo {
        let card = self.spaces.selected();
        let project = match card {
            Some(card) => { self.spaces.find(card) }.map(|(space, _)| space.project.clone()),
            // Without a task, no project of a group is chosen.
            None if self.spaces.shown_group().is_some() => None,
            None => Some(self.spaces.shown().project.clone()),
        };
        let shown = self.spaces.shown_group();
        let group = shown.or_else(|| self.spaces.group_of(&self.spaces.shown().project));
        TalkTo {
            card,
            project,
            group: group.map(|group| group.id.clone()),
        }
    }

    pub(crate) fn talk_to(&mut self, to: TalkTo, action: KeyAction) {
        let nobody = match (action, to) {
            (
                KeyAction::TalkToProject,
                TalkTo {
                    project: Some(project),
                    ..
                },
            ) => return self.open_lead(project),
            (KeyAction::TalkToProject, _) => say!("No project is chosen here.").to_owned(),
            (
                KeyAction::TalkToGroup,
                TalkTo {
                    group: Some(group), ..
                },
            ) => return self.open_lead(group),
            (KeyAction::TalkToGroup, _) => say!("This project is in no group.").to_owned(),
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
                say!("Task {id} is gone.", id = card.task)
            }
            _ => say!("There is no task here.").to_owned(),
        };
        self.bottom = Bottom::Wrong(nobody);
    }

    pub(crate) fn name_of(&self, entry: &Entry) -> Option<String> {
        match entry {
            Entry::Project(project) => {
                { self.spaces.by_project(project) }.map(|space| space.label.clone())
            }
            Entry::Group(id) => self.spaces.group(id).map(|group| group.name.to_string()),
        }
    }

    /// Those that can be talked to from the board but not with a key after `talk`, which has an
    /// entry of its own.
    pub(crate) fn talks_without_asking(&self) -> Vec<(KeyAction, String)> {
        let keys = self.settings.keys();
        let after = { keys.of(KeyAction::Talk).iter() }
            .flat_map(|talk| self.after(Screen::Board, talk.first))
            .map(|(_, action)| action)
            .collect::<Vec<_>>();
        let to = self.who_is_there();
        let task = to.card.map(|card| {
            let name = say!("Talk to task {id}", id = card.task);
            (KeyAction::TalkToTask, name)
        });
        let leads = self.leads_of(&to);
        let leads = leads.map(|(action, name)| (action, say!("Talk to the lead of {name}", name)));
        { task.into_iter().chain(leads) }
            .filter(|(action, _)| !after.contains(action))
            .collect()
    }

    fn leads_of(&self, to: &TalkTo) -> impl Iterator<Item = (KeyAction, String)> {
        let project = to.project.clone().map(Entry::Project);
        let group = to.group.clone().map(Entry::Group);
        let all = [
            (KeyAction::TalkToProject, project),
            (KeyAction::TalkToGroup, group),
        ];
        all.into_iter()
            .filter_map(|(action, of)| Some((action, self.name_of(&of?)?)))
    }

    /// `label` gives the key of each that has one now. Those without one are there only if
    /// `has_all`.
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
        let task = to.card.map(|card| say!("Task {id}", id = card.task));
        let task = task.and_then(|name| button(KeyAction::TalkToTask, name));
        let lead = |action, name: &str| button(action, say!("Lead of {name}", name));
        let leads = self.leads_of(to);
        let leads: Vec<_> = leads
            .filter_map(|(action, name)| Some((action, name, lead(action, "")?)))
            .collect();
        // Each has an empty cell after it.
        let around = leads.iter().map(|(_, _, empty)| empty);
        let taken = { task.iter().chain([cancel]).chain(around) }
            .map(|button| usize::from(button.width()) + 1)
            .sum::<usize>();
        let mut left = usize::from(room).saturating_sub(taken);
        let mut all = Vec::from_iter(task);
        let mut names: Vec<_> = leads.iter().map(|(_, name, _)| width(name)).collect();
        for (action, name, _) in leads {
            // What the names after it do not need is for this one, which gets its share at least.
            let share = left / names.len();
            names.remove(0);
            let others = names.iter().sum::<usize>();
            let name = fit(&name, share.max(left.saturating_sub(others)));
            left = left.saturating_sub(width(&name));
            all.extend(lead(action, &name));
        }
        all
    }
}

#[cfg(test)]
mod tests;
