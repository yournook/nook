//! What an app knows of a machine at one moment. To clone it costs nothing.

use std::collections::BTreeSet;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use nook_protocol::account::AccountList;
use nook_protocol::base::BaseStatus;
use nook_protocol::board::{Board, Group};
use nook_protocol::lead::LeadOf;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::{GroupId, ProjectGroup};
use nook_protocol::stop::Stop;
use nook_protocol::subscription::{LiveTasks, Slots};
use nook_protocol::task::{Task, TaskId, TaskState};
use nook_protocol::usage::Usage;
use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::clean::one_line;

/// It never changes for the same daemon, because what is kept on the device is known by it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MachineId(pub String);

impl MachineId {
    /// The one that the app runs on. This is no text for a person, and the same in each language.
    #[must_use]
    pub fn this_computer() -> Self {
        Self("this computer".to_owned())
    }
}

impl fmt::Display for MachineId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Two machines can both have a project `app`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ProjectKey {
    pub machine: MachineId,
    pub project: ProjectName,
}

impl ProjectKey {
    #[must_use]
    pub fn task(&self, task: TaskId) -> TaskKey {
        TaskKey {
            machine: self.machine.clone(),
            project: self.project.clone(),
            task,
        }
    }
}

/// A lead on one machine.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LeadKey {
    pub machine: MachineId,
    pub of: LeadOf,
}

/// The numbers of tasks begin again in each project.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TaskKey {
    pub machine: MachineId,
    pub project: ProjectName,
    pub task: TaskId,
}

impl TaskKey {
    #[must_use]
    pub fn of_project(&self) -> ProjectKey {
        ProjectKey {
            machine: self.machine.clone(),
            project: self.project.clone(),
        }
    }
}

/// What has to be updated before the app and the daemon understand each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Older {
    App,
    Nook,
}

/// How the connection to the daemon stands. In every state but [`Link::Online`], the rest of the
/// snapshot is what was known last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// Before the first answer.
    Connecting,
    Online,
    /// It is tried again and again by itself.
    Offline {
        why: String,
    },
    /// Nobody starts it by itself. [`Machine::connect_again`](crate::Machine::connect_again) does.
    NotRunning,
    OtherVersion {
        older: Older,
        /// What to update.
        says: String,
    },
    /// A person has to do something, such as to pair again.
    Refused {
        why: String,
    },
}

impl Link {
    #[must_use]
    pub fn is_online(&self) -> bool {
        *self == Self::Online
    }

    /// A sentence for the row above the board, or `None` if nothing is wrong.
    #[must_use]
    pub fn says(&self) -> Option<String> {
        Some(match self {
            Self::Connecting | Self::Online => return None,
            Self::Offline { why } => say!("No connection, trying again: {why}.", why),
            Self::NotRunning => say!("The nook daemon does not run.").to_owned(),
            Self::OtherVersion { says, .. } => says.clone(),
            Self::Refused { why } => say!("No connection: {why}.", why),
        })
    }
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub machine: MachineId,
    /// As the person calls it.
    pub name: String,
    pub link: Link,
    /// In the order in which they were added to nook. Empty until the daemon has answered once.
    pub projects: Vec<ProjectView>,
    pub groups: Vec<ProjectGroup>,
    /// The home directory there.
    pub home: Option<PathBuf>,
    /// `None` if it is not followed, and before the first answer.
    pub usage: Option<UsageView>,
}

#[derive(Debug, Clone)]
pub struct UsageView {
    pub usages: Arc<Vec<Usage>>,
    pub accounts: Arc<AccountList>,
}

#[derive(Debug, Clone)]
pub struct ProjectView {
    pub key: ProjectKey,
    /// For a person, and different from that of every other project there.
    pub label: String,
    pub group: Option<GroupId>,
    /// `None` until the tasks were read once.
    pub live: Option<Arc<LiveTasks>>,
    /// Whether the daemon can open a terminal. It is one from before if it never tells which are open.
    pub knows_terminals: bool,
    /// Why the daemon does not tell about it, if it does not.
    pub refused: Option<String>,
}

impl ProjectView {
    pub fn tasks(&self) -> impl Iterator<Item = &Task> {
        self.live.iter().flat_map(|live| live.tasks())
    }

    #[must_use]
    pub fn task(&self, id: TaskId) -> Option<&Task> {
        self.live.as_ref()?.task(id)
    }

    /// How many tasks wait for the person.
    #[must_use]
    pub fn needs_you(&self) -> usize {
        self.tasks().filter(|task| task.needs_person()).count()
    }

    #[must_use]
    pub fn slots(&self) -> Option<Slots> {
        self.live.as_ref()?.slots()
    }

    #[must_use]
    pub fn stop(&self) -> Option<&Stop> {
        self.live.as_ref()?.stop()
    }

    /// `None` until the daemon has said it, or if it cannot read the branch.
    #[must_use]
    pub fn base(&self) -> Option<&BaseStatus> {
        self.live.as_ref()?.base()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Project(ProjectName),
    Group(GroupId),
    All,
}

/// Where a task is in one [`Snapshot`]. In another one it can mean another task, so an app keeps
/// the [`TaskKey`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Spot {
    /// The place in [`Snapshot::projects`].
    pub project: usize,
    pub task: TaskId,
}

impl Snapshot {
    /// The columns of a board, each in its order.
    #[must_use]
    pub fn board(&self, scope: &Scope) -> Board<Spot> {
        let projects = self.projects.iter().enumerate();
        let here = projects.filter(|(_, project)| match scope {
            Scope::Project(name) => project.key.project == *name,
            Scope::Group(group) => project.group.as_ref() == Some(group),
            Scope::All => true,
        });
        Board::of(here.flat_map(|(at, project)| {
            project.tasks().map(move |task| {
                let spot = Spot {
                    project: at,
                    task: task.id,
                };
                (at, spot, task)
            })
        }))
    }

    /// Above the closed tasks of a board, which names whose they are. The board of every project has
    /// them all.
    #[must_use]
    pub fn closed_title(&self, scope: &Scope) -> String {
        let of = match scope {
            Scope::Project(name) => self.project(name).map(|project| project.label.clone()),
            Scope::Group(id) => {
                let group = self.groups.iter().find(|group| group.id == *id);
                group.map(|group| one_line(&group.name.to_string()))
            }
            Scope::All => None,
        };
        of.map_or_else(
            || say!("Closed tasks").to_owned(),
            |name| say!("Closed tasks of {name}", name),
        )
    }

    /// Every task that waits for the person, in the order of the board.
    #[must_use]
    pub fn waiting(&self) -> Vec<TaskKey> {
        let board = self.board(&Scope::All);
        let column = board.column(Group::NeedsYou).iter();
        column.filter_map(|&spot| self.key(spot)).collect()
    }

    #[must_use]
    pub fn needs_you(&self) -> usize {
        self.projects.iter().map(ProjectView::needs_you).sum()
    }

    #[must_use]
    pub fn at(&self, spot: Spot) -> Option<(&ProjectView, &Task)> {
        let project = self.projects.get(spot.project)?;
        Some((project, project.task(spot.task)?))
    }

    #[must_use]
    pub fn key(&self, spot: Spot) -> Option<TaskKey> {
        Some(self.projects.get(spot.project)?.key.task(spot.task))
    }

    #[must_use]
    pub fn project(&self, name: &ProjectName) -> Option<&ProjectView> {
        self.projects.iter().find(|it| it.key.project == *name)
    }

    /// `None` also if the key is of another machine.
    #[must_use]
    pub fn task(&self, key: &TaskKey) -> Option<&Task> {
        let is_here = key.machine == self.machine;
        self.project(&key.project)
            .filter(|_| is_here)?
            .task(key.task)
    }

    /// The tasks that wait for the person here and did not in `before`, for a notice of the system.
    /// The tasks of a project that was read for the first time are not new.
    #[must_use]
    pub fn new_since(&self, before: &Self) -> Vec<TaskKey> {
        let known: BTreeSet<_> = { before.projects.iter() }
            .filter(|project| project.live.is_some())
            .map(|project| &project.key)
            .collect();
        let waited = |key: &TaskKey| before.task(key).is_some_and(Task::needs_person);
        { self.waiting().into_iter() }
            .filter(|key| known.contains(&key.of_project()) && !waited(key))
            .collect()
    }

    /// The tasks that Nook has merged by itself since `before`, where they were still open.
    #[must_use]
    pub fn merged_since(&self, before: &Self) -> Vec<TaskKey> {
        let tasks = { self.projects.iter() }.flat_map(|project| {
            project
                .tasks()
                .map(|task| (project.key.task(task.id), task))
        });
        let is_new = |key: &TaskKey| before.task(key).is_some_and(|task| !task.state.is_closed());
        let merged = tasks.filter(|(key, task)| {
            task.state == TaskState::Merged && task.was_merged_by_nook() && is_new(key)
        });
        merged.map(|(key, _)| key).collect()
    }
}
