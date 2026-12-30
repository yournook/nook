//! What is recorded about where a task starts, and when it cannot, because the changes that it
//! needs conflict.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::task::{TaskId, TaskState};
use crate::text::one_line;

/// The data of [`Event::StartConflicted`](crate::event::Event::StartConflicted). The changes of
/// tasks that this one needs do not go together. Recorded with the change to Waiting, where it
/// stays until one of the tasks has another commit, was merged, or is not needed anymore.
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
    pub fn holds<'a>(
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

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{Conflicting, StartConflict};
    use crate::earlier::event::samples::sample_built_on;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::task::{TaskId, TaskState};

    #[must_use]
    pub fn all() -> Vec<Response> {
        vec![
            sample_recorded(34, Event::StartConflicted(sample_conflict())),
            sample_recorded(42, Event::StartFound(sample_built_on())),
        ]
    }

    #[must_use]
    pub fn sample_conflict() -> StartConflict {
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
