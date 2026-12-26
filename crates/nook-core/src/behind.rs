//! What becomes of the tasks that wait for one that was dropped or cleaned.
//!
//! They never start by themselves, so a person chooses one of three [ways](Way) for all of
//! them at once. The command line and the terminal UI offer the same ways with the words that
//! are here. Nook never chooses one.
//!
//! Only tasks in Waiting are behind another one, so no way touches a task that has started.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::dependency::{circle_of_tasks, issue_of};
use crate::event::{Event, StateChanged};
use crate::queue::Reschedule;
use crate::status::TaskReport;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

/// What a person can do with the tasks behind one that was dropped or cleaned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// Those that wait for the task itself do not wait for it anymore.
    DoNotWait,
    /// Those that wait for the task itself wait for this one instead.
    WaitFor(TaskId),
    /// All of them are dropped, also those that wait only through another one.
    DropAll,
}

impl Way {
    /// What the way is called, for people.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::DoNotWait => "do not wait",
            Self::WaitFor(_) => "wait for another",
            Self::DropAll => "drop them all",
        }
    }
}

/// The tasks that wait for one, each list sorted by ID.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Behind {
    /// Those that wait for the task itself.
    pub direct: Vec<TaskId>,
    /// Those that wait for it only through another one that waits.
    pub through: Vec<TaskId>,
}

/// What came out of a request about the tasks behind one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Planned {
    /// Nothing was changed. These are the tasks, with the title of each in the order of
    /// [`Behind::all`].
    Shown(Behind, Vec<String>),
    /// The way was taken for these tasks, which are as they are after it.
    Changed(Vec<TaskReport>),
}

impl Behind {
    /// Those of `tasks` that wait for the task `id`.
    pub fn of<'a>(id: TaskId, tasks: impl IntoIterator<Item = &'a Task>) -> Self {
        let waiting = { tasks.into_iter() }.filter(|task| task.state == TaskState::Waiting);
        let needs: BTreeMap<_, _> = waiting.map(|task| (task.id, task.needs())).collect();
        let those_that_need = |id: TaskId| {
            let needing = needs.iter().filter(move |(_, needs)| needs.contains(&id));
            needing.map(|(&task, _)| task)
        };
        let direct: Vec<_> = those_that_need(id).collect();
        let mut all: BTreeSet<_> = direct.iter().copied().collect();
        let mut next = direct.clone();
        while let Some(on) = next.pop() {
            next.extend(those_that_need(on).filter(|&task| all.insert(task)));
        }
        let through = all.into_iter().filter(|task| !direct.contains(task));
        Self {
            through: through.collect(),
            direct,
        }
    }

    /// The direct ones and then the others.
    pub fn all(&self) -> impl Iterator<Item = TaskId> {
        self.direct.iter().chain(&self.through).copied()
    }

    /// Whether no task waits.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        // Whoever waits through another one has a direct one before it.
        self.direct.is_empty()
    }

    /// The tasks that `way` changes.
    #[must_use]
    pub fn changed_by(&self, way: Way) -> Vec<TaskId> {
        match way {
            Way::DoNotWait | Way::WaitFor(_) => self.direct.clone(),
            Way::DropAll => self.all().collect(),
        }
    }

    /// Says what `way` does to the tasks behind the task `id`, and which ones stay as they are.
    #[must_use]
    pub fn says(&self, id: TaskId, way: Way) -> String {
        match way {
            Way::DoNotWait => {
                let direct = listed(&self.direct);
                format!("takes task {id} away from {direct}{}", self.rest())
            }
            Way::WaitFor(other) => self.says_wait_for(&format!("task {other}")),
            Way::DropAll => format!("drops {}", listed(&self.changed_by(way))),
        }
    }

    /// Says the same of [`Way::WaitFor`], with a name for the other task.
    #[must_use]
    pub fn says_wait_for(&self, other: &str) -> String {
        let direct = listed(&self.direct);
        format!("makes {direct} wait for {other} instead{}", self.rest())
    }

    /// Names those that a way leaves as they are.
    fn rest(&self) -> String {
        if self.through.is_empty() {
            return String::new();
        }
        format!(", with {} still behind", listed(&self.through))
    }

    /// What has to be recorded to take `way` for the tasks behind the task `id`, for each task
    /// of its own. `has_worktree` tells of one that waits whether an earlier run left it a
    /// worktree.
    ///
    /// # Errors
    ///
    /// Fails with every reason why one of them cannot be changed so.
    pub(crate) fn events(
        &self,
        id: TaskId,
        way: Way,
        tasks: &BTreeMap<TaskId, Task>,
        has_worktree: impl Fn(&Task) -> bool,
    ) -> Result<Vec<(TaskId, Event)>, Error> {
        let mut mistakes = Vec::new();
        let other = match way {
            Way::WaitFor(other) => {
                mistakes.extend(why_not_wait_for(other, id, tasks));
                Some(other)
            }
            Way::DoNotWait | Way::DropAll => None,
        };
        let mut events = Vec::new();
        let changed = self.changed_by(way).into_iter();
        for task in changed.filter_map(|task| tasks.get(&task)) {
            if way == Way::DropAll {
                if has_worktree(task) {
                    mistakes.push(format!(
                        "task {} still has the worktree of an earlier run, so drop it by itself \
                         first",
                        task.id
                    ));
                } else {
                    let reason = format!("dropped by the user with task {id}");
                    let change = StateChanged::new(task.state, Trigger::Drop, reason)?;
                    events.push((task.id, Event::StateChanged(change)));
                }
                continue;
            }
            let on_github = issue_of(id, &task.blocked_by).map(|issue| {
                format!(
                    "task {} waits for task {id} because {issue} blocks its issue; remove that \
                     on GitHub",
                    task.id
                )
            });
            let needs_of = |id| tasks.get(&id).map_or_default(Task::needs);
            let after = other.as_slice();
            let circle = circle_of_tasks(task.id, after, needs_of)
                .map(|circle| format!("the tasks would wait for each other in a circle: {circle}"));
            let why_not: Vec<_> = on_github.into_iter().chain(circle).collect();
            if !why_not.is_empty() {
                mistakes.extend(why_not);
                continue;
            }
            let change = Reschedule {
                after: after.to_vec(),
                not_after: vec![id],
                ..Reschedule::default()
            };
            events.push((task.id, Event::Rescheduled(change.of(task)?)));
        }
        if mistakes.is_empty() {
            return Ok(events);
        }
        Err(Error::other(mistakes.join("; ")))
    }
}

/// Why no task can wait for the task `other` instead of the task `id`, if that is so.
fn why_not_wait_for(other: TaskId, id: TaskId, tasks: &BTreeMap<TaskId, Task>) -> Option<String> {
    let Some(task) = tasks.get(&other) else {
        return Some(format!("there is no task {other} in this project"));
    };
    let state = task.state;
    if state.is_closed() {
        return Some(format!(
            "task {other} is {state}; only an open task can be waited for"
        ));
    }
    // If it is behind the task `id` too, there would be a circle, which is told as such.
    let holders = task.stuck_behind().iter().map(|holder| holder.task);
    let holders: Vec<_> = holders.filter(|&holder| holder != id).collect();
    if holders.is_empty() {
        return None;
    }
    Some(format!(
        "task {other} is stuck itself behind {}, so whatever waits for it would be too; plan what \
         is behind {} first",
        listed(&holders),
        if holders.len() == 1 {
            "that one"
        } else {
            "those"
        }
    ))
}

/// Fails unless `task` was given up, so that those behind it need a person.
pub(crate) fn ensure_given_up(task: &Task) -> Result<(), Error> {
    if matches!(task.state, TaskState::Dropped | TaskState::Cleaned) {
        return Ok(());
    }
    Err(Error::other(format!(
        "task {} is {}; only the tasks behind one that was dropped or cleaned need this",
        task.id,
        task.state.as_str().replace('_', " ")
    )))
}

/// Names `tasks`: `task 2`, or `tasks 2, 3`.
#[must_use]
pub fn listed(tasks: &[TaskId]) -> String {
    let ids: Vec<_> = tasks.iter().map(ToString::to_string).collect();
    let what = if ids.len() == 1 { "task" } else { "tasks" };
    format!("{what} {}", ids.join(", "))
}

#[cfg(test)]
mod tests;
