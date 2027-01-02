//! Who can be talked to from the board, and where a terminal can be opened. `talk` and `terminal`
//! wait there for [one more key](crate::second_key).

use nook_protocol::task::TaskId;
use nook_words::say;

use crate::app::{App, Bottom};
use crate::console::ShellOf;
use crate::keys::Press;
use crate::machine::{MachineGroup, ProjectKey};
use crate::parts::Button;
use crate::project_group::{Card, Entry};
use crate::text::{fit, width};
use nook_client::ui_settings::{KeyAction, Screen};

/// What was there when the first key was pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct There {
    card: Option<Card>,
    project: Option<ProjectKey>,
    /// The one on the screen, or that of the project on the screen.
    group: Option<MachineGroup>,
}

impl There {
    /// `None` if `action` is for nothing of this.
    pub(crate) fn has(there: Option<&Self>, action: KeyAction) -> Option<bool> {
        Some(match action {
            KeyAction::TalkToTask | KeyAction::TerminalOfTask => {
                there.is_some_and(|it| it.card.is_some())
            }
            KeyAction::TalkToProject | KeyAction::TerminalOfProject => {
                there.is_some_and(|it| it.project.is_some())
            }
            KeyAction::TalkToGroup => there.is_some_and(|it| it.group.is_some()),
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
    pub(crate) fn what_is_there(&self) -> There {
        let card = self.spaces.selected();
        let project = match card {
            Some(card) => { self.spaces.find(card) }.map(|(space, _)| space.project.clone()),
            // Without a task, no project of a group is chosen.
            None if self.spaces.shown_group().is_some() => None,
            None => Some(self.spaces.shown().project.clone()),
        };
        let shown = self.spaces.shown_group();
        let group = shown.or_else(|| self.spaces.group_of(&self.spaces.shown().project));
        There {
            card,
            project,
            group: group.map(|group| group.id.clone()),
        }
    }

    /// For one that [answers](KeyAction::answers) another.
    pub(crate) fn answer(&mut self, there: There, action: KeyAction) {
        let There {
            card,
            project,
            group,
        } = there;
        let no_task = || say!("There is no task here.").to_owned();
        let no_project = || say!("No project is chosen here.").to_owned();
        let chosen = card.filter(|&card| self.spaces.find(card).is_some());
        let gone = || card.map_or_else(no_task, |card| say!("Task {id} is gone.", id = card.task));
        let nothing = match action {
            KeyAction::TalkToTask => match chosen {
                Some(card) => {
                    self.choose(card);
                    return self.talk_to_current();
                }
                None => gone(),
            },
            KeyAction::TerminalOfTask => match chosen {
                Some(card) => {
                    self.choose(card);
                    return self.open_shell_here();
                }
                None => gone(),
            },
            KeyAction::TalkToProject => match project {
                Some(project) => return self.open_lead(project),
                None => no_project(),
            },
            KeyAction::TerminalOfProject => match project {
                Some(project) => {
                    let task = None;
                    return self.open_shell(ShellOf { project, task });
                }
                None => no_project(),
            },
            _ => match group {
                Some(group) => return self.open_lead(group),
                None => say!("This project is in no group.").to_owned(),
            },
        };
        self.bottom = Bottom::Wrong(nothing);
    }

    pub(crate) fn name_of(&self, entry: &Entry) -> Option<String> {
        match entry {
            Entry::Project(project) => {
                { self.spaces.by_project(project) }.map(|space| space.label.clone())
            }
            Entry::Group(id) => self.spaces.group(id).map(|group| group.name.to_string()),
        }
    }

    /// What can be reached from the board but not with a key after the one that asks, which has an
    /// entry of its own.
    pub(crate) fn answers_without_asking(&self) -> Vec<(KeyAction, String)> {
        let keys = self.settings.keys();
        let asking = [KeyAction::Talk, KeyAction::Terminal];
        let after = { asking.iter().flat_map(|&it| keys.of(it)) }
            .flat_map(|first| self.after(Screen::Board, first.first))
            .map(|(_, action)| action)
            .collect::<Vec<_>>();
        let there = self.what_is_there();
        let task = there.card.map(|card| card.task);
        let talks = task.map(|id| (KeyAction::TalkToTask, say!("Talk to task {id}", id)));
        let leads = self.leads_of(&there);
        let leads = leads.map(|(action, name)| (action, say!("Talk to the lead of {name}", name)));
        let of_task = task.map(|task| (KeyAction::TerminalOfTask, terminal_of_task(task)));
        let of_project = self.project_of(&there);
        let of_project = of_project.map(|name| (KeyAction::TerminalOfProject, terminal_of(&name)));
        { talks.into_iter().chain(leads) }
            .chain(of_task)
            .chain(of_project)
            .filter(|(action, _)| !after.contains(action))
            .collect()
    }

    fn leads_of(&self, there: &There) -> impl Iterator<Item = (KeyAction, String)> {
        let project = there.project.clone().map(Entry::Project);
        let group = there.group.clone().map(Entry::Group);
        let all = [
            (KeyAction::TalkToProject, project),
            (KeyAction::TalkToGroup, group),
        ];
        all.into_iter()
            .filter_map(|(action, of)| Some((action, self.name_of(&of?)?)))
    }

    fn project_of(&self, there: &There) -> Option<String> {
        self.name_of(&Entry::Project(there.project.clone()?))
    }

    /// `label` gives the key of each that has one now. Those without one are there only for the
    /// action that `asks`.
    pub(crate) fn buttons_for_what(
        &self,
        there: &There,
        asks: Option<KeyAction>,
        label: impl Fn(KeyAction) -> Option<String>,
        room: u16,
        cancel: &Button,
    ) -> Vec<Button> {
        let button = |action: KeyAction, name: String| {
            if asks.is_some() && action.answers() != asks {
                return None;
            }
            let label = label(action).or_else(|| asks.is_some().then(String::new))?;
            Some(Button::new(Press::Do(action), label, name))
        };
        // The row says already for what it asks.
        let named = |action, name: &str| match action {
            KeyAction::TerminalOfProject if asks.is_some() => name.to_owned(),
            KeyAction::TerminalOfProject => terminal_of(name),
            _ => say!("Lead of {name}", name),
        };
        let task = there.card.map(|card| card.task);
        let tasks = task.into_iter().flat_map(|task| {
            let id = || say!("Task {id}", id = task);
            let of_terminal = match asks {
                Some(_) => id(),
                None => terminal_of_task(task),
            };
            [
                (KeyAction::TalkToTask, id()),
                (KeyAction::TerminalOfTask, of_terminal),
            ]
        });
        let mut all: Vec<_> = tasks.filter_map(|(it, name)| button(it, name)).collect();
        let of_project = self.project_of(there);
        let projects = of_project.map(|name| (KeyAction::TerminalOfProject, name));
        let others: Vec<_> = { self.leads_of(there).chain(projects) }
            .filter_map(|(action, name)| {
                let empty = button(action, named(action, ""))?;
                Some((action, name, empty))
            })
            .collect();
        // Each has an empty cell after it.
        let around = others.iter().map(|(_, _, empty)| empty);
        let taken = { all.iter().chain([cancel]).chain(around) }
            .map(|button| usize::from(button.width()) + 1)
            .sum::<usize>();
        let mut left = usize::from(room).saturating_sub(taken);
        let mut widths: Vec<_> = others.iter().map(|(_, name, _)| width(name)).collect();
        for (action, name, _) in others {
            // What the names after it do not need is for this one, which gets its share at least.
            let share = left / widths.len();
            widths.remove(0);
            let others = widths.iter().sum::<usize>();
            let name = fit(&name, share.max(left.saturating_sub(others)));
            left = left.saturating_sub(width(&name));
            all.extend(button(action, named(action, &name)));
        }
        all
    }
}

/// What opens it, beside other actions.
fn terminal_of(project: &str) -> String {
    say!("Terminal of {project}", project)
}

fn terminal_of_task(task: TaskId) -> String {
    say!("Terminal of task {task}", task)
}

#[cfg(test)]
mod tests;
