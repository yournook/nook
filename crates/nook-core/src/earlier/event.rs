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

impl BuiltOn {
    /// Names the tasks, such as `task 1 and task 2`.
    #[must_use]
    pub fn tasks(&self) -> String {
        let tasks = { self.of.iter() }.map(|of| format!("task {}", of.task));
        tasks.collect::<Vec<_>>().join(" and ")
    }
}

/// The data of [`Event::UpdateConflicted`]. Newer changes of the earlier tasks conflict with
/// those of the task, so the branch did not get them. The agent of the task can solve that.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateConflict {
    /// The commit of the task that conflicts.
    pub commit: String,
    /// What the branch is built on once the agent has merged the start of it.
    pub built_on: BuiltOn,
    /// The files in conflict.
    pub files: Vec<String>,
}

/// The data of [`Event::UpdatePrepared`], recorded when the checks of a task run again with
/// newer changes of the earlier tasks. Nook merged those with the commit of the task, and the
/// run moves the branch to the merge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Update {
    /// The commit of the task that was merged.
    pub commit: String,
    /// What the branch is built on once it has the update.
    pub built_on: BuiltOn,
    /// The merge.
    pub merged: String,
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
    use super::{BuiltOn, Taken, Update, UpdateConflict};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::task::TaskId;

    pub(crate) fn all() -> Vec<Response> {
        let update = Update {
            commit: "c0ffee".to_owned(),
            built_on: sample_built_on(),
            merged: "m3r6e".to_owned(),
        };
        vec![
            sample_recorded(35, Event::ChangesTaken(sample_built_on())),
            sample_recorded(36, Event::UpdatePrepared(Box::new(update))),
            sample_recorded(37, Event::UpdateConflicted(Box::new(sample_conflict()))),
        ]
    }

    pub(crate) fn sample_conflict() -> UpdateConflict {
        UpdateConflict {
            commit: "c0ffee".to_owned(),
            built_on: sample_built_on(),
            files: vec!["src/lib.rs".to_owned()],
        }
    }

    fn sample_built_on() -> BuiltOn {
        BuiltOn {
            start: "ba5e2".to_owned(),
            of: vec![Taken {
                task: TaskId::new(1).unwrap(),
                commit: Some("c2".to_owned()),
            }],
            from_github: None,
        }
    }
}
