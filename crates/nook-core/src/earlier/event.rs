//! What is recorded about the changes of earlier tasks that the branch of a task has.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
use crate::task::TaskId;

/// The data of [`Event::ChangesTaken`]. The branch of the task has the changes of the tasks
/// that it needs, as they were in these commits. Recorded when the branch is made, and when
/// it has got newer ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuiltOn {
    /// The commit that has all of them. What the task changed is compared with it.
    pub start: String,
    /// The tasks, by their numbers.
    pub of: Vec<Taken>,
    /// The commit of the base branch that GitHub named, if the start has it and the branch
    /// in the repository did not.
    pub from_github: Option<String>,
}

/// An earlier task, and the commit with its changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Taken {
    pub task: TaskId,
    /// `None` if it had changed nothing.
    pub commit: Option<String>,
}

/// The data of [`Event::UpdatePrepared`]. Nook merged newer changes of the earlier tasks
/// with those of the task, without touching its branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Update {
    /// The commit of the task that was merged.
    pub commit: String,
    /// What the branch is built on once it has the update.
    pub built_on: BuiltOn,
    /// The merge, which the branch moves to. `None` if there is a conflict.
    pub merged: Option<String>,
    /// The files in conflict, by their paths in the repository.
    pub files: Vec<String>,
}

impl Update {
    /// Whether only an agent or a person can bring it in.
    #[must_use]
    pub fn conflicts(&self) -> bool {
        self.merged.is_none()
    }

    /// The tasks whose changes it brings in, such as `task 1 and task 2`.
    #[must_use]
    pub fn tasks(&self) -> String {
        let tasks = { self.built_on.of.iter() }.map(|of| format!("task {}", of.task));
        tasks.collect::<Vec<_>>().join(" and ")
    }
}

impl EventStore {
    /// Records that the branch of the task `id` has the changes in `built_on`.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_changes_taken(
        &mut self,
        id: TaskId,
        built_on: BuiltOn,
    ) -> Result<(), Error> {
        self.record(id, Event::ChangesTaken(built_on))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{BuiltOn, Taken, Update};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::task::TaskId;

    pub(crate) fn all() -> Vec<Response> {
        vec![
            sample_recorded(35, Event::ChangesTaken(sample_built_on())),
            sample_recorded(36, Event::UpdatePrepared(Box::new(sample_update()))),
        ]
    }

    pub(crate) fn sample_built_on() -> BuiltOn {
        BuiltOn {
            start: "ba5e2".to_owned(),
            of: vec![Taken {
                task: TaskId::new(1).unwrap(),
                commit: Some("c2".to_owned()),
            }],
            from_github: None,
        }
    }

    /// One with a conflict.
    pub(crate) fn sample_update() -> Update {
        Update {
            commit: "c0ffee".to_owned(),
            built_on: sample_built_on(),
            merged: None,
            files: vec!["src/lib.rs".to_owned()],
        }
    }
}
