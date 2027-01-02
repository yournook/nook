use std::collections::BTreeMap;
use std::num::NonZeroUsize;

use serde::{Deserialize, Serialize};

use crate::base::BaseStatus;
use crate::hold::Hold;
use crate::issue::Issue;
use crate::issue::known::IssueSync;
use crate::open_terminal::OpenTerminals;
use crate::protocol::{NoRoom, Response, Snapshot, TaskActivity};
use crate::stop::Stop;
use crate::task::fold::fold;
use crate::task::{NotClosed, Task, TaskId, TaskState};

pub(crate) mod protocol;

/// The tasks in `used` are counted when the message is made, so it can be ahead of the events that
/// the client has received. A new `max_parallel` in a `nook.toml` shows with the next event,
/// because nothing else makes the subscription read the files again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slots {
    /// `None` if the settings could not be read.
    pub max_parallel: Option<NonZeroUsize>,
    /// The Preparing, Running, and Verifying tasks, without the conversations.
    pub used: u32,
}

/// What a client that follows a project knows, kept up to date from the messages of a
/// `Subscription`. It takes in an event as the event store does, so that both know the same tasks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveTasks {
    tasks: BTreeMap<TaskId, Task>,
    slots: Option<Slots>,
    stop: Option<Stop>,
    base: Option<BaseStatus>,
    issues: Option<IssueSync>,
    no_room: Option<Box<NoRoom>>,
    /// Each with the event of the state that the task had.
    not_closed: BTreeMap<TaskId, (u64, NotClosed)>,
    terminals: OpenTerminals,
    /// Each with the commit that was tried.
    not_merged: BTreeMap<TaskId, (String, String)>,
}

impl LiveTasks {
    /// Takes in the next message of a subscription. Any other message is ignored.
    pub fn apply(&mut self, message: Response) {
        match message {
            Response::Snapshot(Snapshot { tasks, .. }) => {
                self.tasks = tasks.into_iter().map(|task| (task.id, task)).collect();
            }
            Response::Event(recorded) => fold(&mut self.tasks, &recorded),
            Response::Slots(slots) => self.slots = Some(slots),
            Response::ProjectStop { stop } => self.stop = stop,
            Response::ProjectBase { base } => self.base = base,
            Response::IssueSync { issues } => self.issues = issues,
            Response::Activity(TaskActivity { task, activity }) => {
                if let Some(task) = self.tasks.get_mut(&task) {
                    task.tell(Some(activity));
                }
            }
            Response::NoRoom { no_room } => self.no_room = no_room.map(Box::new),
            Response::TasksNotClosed { tasks } => {
                let tasks = tasks.into_iter();
                let tasks = tasks.map(|it| (it.task, (it.state_event, NotClosed::from(it))));
                self.not_closed = tasks.collect();
            }
            Response::OpenTerminals(terminals) => self.terminals = terminals,
            Response::TasksNotMerged { tasks } => {
                let tasks = tasks.into_iter();
                self.not_merged = tasks.map(|it| (it.task, (it.commit, it.why))).collect();
            }
            _ => {}
        }
        let hold = self.hold_of_queue();
        for task in self.tasks.values_mut() {
            // A conversation waits for no room.
            let waits = task.state == TaskState::Queued && !task.talks;
            task.no_room = self.no_room.clone().filter(|_| waits);
            task.queue_hold = hold.clone().filter(|_| waits);
            // The task may have gone on since.
            let not_closed = self.not_closed.get(&task.id);
            let not_closed = not_closed.filter(|(state_event, _)| *state_event == task.state_event);
            task.not_closed = not_closed.map(|(_, why)| why.clone());
            task.has_terminal = self.terminals.tasks.contains(&task.id);
            let commit = task.pull_request.as_ref().map(|it| &it.commit);
            let not_merged = self.not_merged.get(&task.id);
            let not_merged = not_merged.filter(|(tried, _)| Some(tried) == commit);
            task.project_is_stopped = self.stop.is_some();
            task.not_merged = not_merged.map(|(_, why)| why.as_str().into());
        }
    }

    fn hold_of_queue(&self) -> Option<Box<Hold>> {
        if self.stop.is_some() {
            return Some(Box::new(Hold::Stopped));
        }
        let Slots { max_parallel, used } = self.slots?;
        let limit = max_parallel?;
        let is_full = usize::try_from(used).is_ok_and(|used| used >= limit.get());
        is_full.then(|| Box::new(Hold::Slots { limit }))
    }

    /// Ordered by ID.
    pub fn tasks(&self) -> impl Iterator<Item = &Task> {
        self.tasks.values()
    }

    #[must_use]
    pub fn task(&self, id: TaskId) -> Option<&Task> {
        self.tasks.get(&id)
    }

    #[must_use]
    pub fn open_task_of(&self, issue: &Issue) -> Option<&Task> {
        let is_of_it = |task: &&Task| {
            let is_same = { task.issue.as_ref() }.is_some_and(|it| it.url == issue.url);
            is_same && !task.state.is_closed()
        };
        self.tasks.values().rfind(is_of_it)
    }

    #[must_use]
    pub fn slots(&self) -> Option<Slots> {
        self.slots
    }

    #[must_use]
    pub fn stop(&self) -> Option<&Stop> {
        self.stop.as_ref()
    }

    #[must_use]
    pub fn base(&self) -> Option<&BaseStatus> {
        self.base.as_ref()
    }

    /// Whether the terminal of a person is open in the clone.
    #[must_use]
    pub fn has_terminal(&self) -> bool {
        self.terminals.clone
    }

    #[must_use]
    pub fn issues(&self) -> Option<&IssueSync> {
        self.issues.as_ref()
    }
}

#[cfg(test)]
mod tests;
