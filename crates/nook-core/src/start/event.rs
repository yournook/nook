//! What is recorded about where a task starts, and when it cannot, because the changes that it
//! needs conflict.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::{BuiltOn, Event, StateChanged, WorktreeCreated};
use crate::store::EventStore;
use crate::task::{TaskId, TaskState};
use crate::text::one_line;
use crate::transition::Trigger;

/// The data of [`Event::StartConflicted`]. The changes of tasks that this one needs do not go
/// together. Recorded with the change to Waiting, where it stays until one of the tasks has
/// another commit, was merged, or is not needed anymore.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartConflict {
    /// The tasks, by their numbers.
    pub tasks: Vec<Conflicting>,
    /// The files in conflict, by their paths in the repository.
    pub files: Vec<String>,
}

/// A task whose changes conflict with those of another one, as it was then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflicting {
    pub task: TaskId,
    /// `passed` or `merged`. The changes of a merged task are in the base branch.
    pub state: TaskState,
    /// The commit with its changes.
    pub commit: Option<String>,
}

impl StartConflict {
    /// Whether nothing has changed since that could solve it, for a task that needs those in
    /// `after`. `now` gives the state and the commit that a task has.
    pub(crate) fn holds<'a>(
        &self,
        after: &[TaskId],
        now: impl Fn(TaskId) -> Option<(TaskState, Option<&'a str>)>,
    ) -> bool {
        self.tasks.iter().all(|then| {
            after.contains(&then.task)
                && now(then.task) == Some((then.state, then.commit.as_deref()))
        })
    }

    /// What the user can do for the task `id`, which waits because of it.
    #[must_use]
    pub fn ways_out(&self, id: TaskId) -> String {
        let open = { self.tasks.iter() }.filter(|task| task.state != TaskState::Merged);
        let open: Vec<_> = open.map(|it| format!("task {}", it.task)).collect();
        let options = { self.tasks.iter() }.map(|it| format!("--not-after {}", it.task));
        let options: Vec<_> = options.collect();
        format!(
            "correct {}, or run `nook task change {id}` with {}, or give it up with `nook task \
             drop {id}`",
            open.join(" or "),
            options.join(" or ")
        )
    }
}

/// Says what conflicts, such as `the changes of task 1 and task 2 conflict in code`. It is safe
/// to print, although an agent chooses the names of the files.
impl fmt::Display for StartConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tasks = self.tasks.iter().map(|it| {
            let merged = if it.state == TaskState::Merged {
                " (merged)"
            } else {
                ""
            };
            format!("task {}{merged}", it.task)
        });
        let tasks: Vec<_> = tasks.collect();
        let files = one_line(&self.files.join(", "));
        write!(
            f,
            "the changes of {} conflict in {files}",
            tasks.join(" and ")
        )
    }
}

impl EventStore {
    /// Records that the branch of the task `id` is about to be made at the start of `built_on`.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_start_found(&mut self, id: TaskId, built_on: BuiltOn) -> Result<(), Error> {
        self.record(id, Event::StartFound(built_on))
    }

    /// Records together that the worktree of the task `id` was made at the start of `built_on`,
    /// and which changes of the tasks that it needs the branch has.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_worktree_at(
        &mut self,
        id: TaskId,
        built_on: BuiltOn,
    ) -> Result<(), Error> {
        let mut events = vec![Event::WorktreeCreated(WorktreeCreated {
            base_commit: built_on.start.clone(),
            contains: built_on.of.iter().map(|of| of.task).collect(),
            from_github: built_on.from_github.clone(),
        })];
        if !built_on.of.is_empty() {
            events.push(Event::ChangesTaken(built_on));
        }
        self.record_if(id, events, |_| true)
    }

    /// Lets the Preparing task `id` wait because of `conflict`, unless it was interrupted
    /// meanwhile.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_start_conflict(
        &mut self,
        id: TaskId,
        conflict: StartConflict,
    ) -> Result<(), Error> {
        let from = TaskState::Preparing;
        let change = StateChanged::new(from, Trigger::ChangesConflict, conflict.to_string())?;
        let events = vec![
            Event::StateChanged(change),
            Event::StartConflicted(conflict),
        ];
        self.record_if(id, events, |task| task.state == from)
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{Conflicting, StartConflict};
    use crate::earlier::event::samples::sample_built_on;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::task::{TaskId, TaskState};

    pub(crate) fn all() -> Vec<Response> {
        vec![
            sample_recorded(34, Event::StartConflicted(sample_conflict())),
            sample_recorded(42, Event::StartFound(sample_built_on())),
        ]
    }

    pub(crate) fn sample_conflict() -> StartConflict {
        let conflicting = |id, state| Conflicting {
            task: TaskId::new(id).unwrap(),
            state,
            commit: Some(format!("c{id}")),
        };
        StartConflict {
            tasks: vec![
                conflicting(5, TaskState::Merged),
                conflicting(6, TaskState::Passed),
            ],
            files: vec!["src/lib.rs".to_owned()],
        }
    }
}

#[cfg(test)]
mod tests;
