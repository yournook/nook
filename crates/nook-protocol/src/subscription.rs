//! The tasks of one project, kept up to date from its events by a client that follows them.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;

use serde::{Deserialize, Serialize};

use crate::hold::Hold;
use crate::issue::Issue;
use crate::issue::known::IssueSync;
use crate::protocol::{NoRoom, Response, Snapshot, TaskActivity};
use crate::stop::Stop;
use crate::task::fold::fold;
use crate::task::{NotClosed, Task, TaskId, TaskState};

pub(crate) mod protocol;

/// How many slots a project has and how many are in use, in a subscription.
///
/// `used` is counted when the message is made. It can be ahead of the events
/// that the client has received, which then show the same tasks starting or
/// ending. A new `max_parallel` in a `nook.toml` shows with the
/// next event, because nothing else makes the subscription read the files again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slots {
    /// The limit from the settings of the project, or `None` if they could not be
    /// read.
    pub max_parallel: Option<NonZeroUsize>,
    /// The number of tasks that are Preparing, Running, or Verifying, without the
    /// conversations.
    pub used: u32,
}

/// What a client that follows a project knows: its tasks, its slots, whether it is stopped, and
/// how far its issues are read, kept up to date from the messages of a `Subscription`.
///
/// It takes in an event as the event store does, so that after a snapshot and the events
/// that follow, both know the same tasks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveTasks {
    tasks: BTreeMap<TaskId, Task>,
    slots: Option<Slots>,
    stop: Option<Stop>,
    issues: Option<IssueSync>,
    no_room: Option<Box<NoRoom>>,
    /// Each with the event of the state that the task had.
    not_closed: BTreeMap<TaskId, (u64, NotClosed)>,
}

impl LiveTasks {
    /// Takes in the next message of a subscription. A snapshot replaces the
    /// tasks, an event or an activity changes one, and `slots`, `project_stop`,
    /// `issue_sync`, `no_room`, and `tasks_not_closed` replace what they are about. Any other
    /// message is ignored.
    pub fn apply(&mut self, message: Response) {
        match message {
            Response::Snapshot(Snapshot { tasks, .. }) => {
                self.tasks = tasks.into_iter().map(|task| (task.id, task)).collect();
            }
            Response::Event(recorded) => fold(&mut self.tasks, &recorded),
            Response::Slots(slots) => self.slots = Some(slots),
            Response::ProjectStop { stop } => self.stop = stop,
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
        }
    }

    /// What holds back every queued task, as far as the daemon has said so.
    fn hold_of_queue(&self) -> Option<Box<Hold>> {
        if self.stop.is_some() {
            return Some(Box::new(Hold::Stopped));
        }
        let Slots { max_parallel, used } = self.slots?;
        let limit = max_parallel?;
        let is_full = usize::try_from(used).is_ok_and(|used| used >= limit.get());
        is_full.then(|| Box::new(Hold::Slots { limit }))
    }

    /// Every task, ordered by ID.
    pub fn tasks(&self) -> impl Iterator<Item = &Task> {
        self.tasks.values()
    }

    /// The task `id`, if the project has it.
    #[must_use]
    pub fn task(&self, id: TaskId) -> Option<&Task> {
        self.tasks.get(&id)
    }

    /// The last task that was started from `issue` and is not closed.
    #[must_use]
    pub fn open_task_of(&self, issue: &Issue) -> Option<&Task> {
        let is_of_it = |task: &&Task| {
            let is_same = { task.issue.as_ref() }.is_some_and(|it| it.url == issue.url);
            is_same && !task.state.is_closed()
        };
        self.tasks.values().rfind(is_of_it)
    }

    /// The slots, once the daemon has sent them.
    #[must_use]
    pub fn slots(&self) -> Option<Slots> {
        self.slots
    }

    /// Why the project is stopped, if the daemon has said that it is.
    #[must_use]
    pub fn stop(&self) -> Option<&Stop> {
        self.stop.as_ref()
    }

    /// How far the issues are read, if the daemon has said that Nook reads them.
    #[must_use]
    pub fn issues(&self) -> Option<&IssueSync> {
        self.issues.as_ref()
    }
}

#[cfg(test)]
mod tests;
