//! What is recorded about the changes of earlier tasks that the branch of a task has.

use serde::{Deserialize, Serialize};

#[cfg(doc)]
use crate::event::Event;
use crate::pull_request::BaseBranch;
use crate::task::TaskId;

/// The data of [`Event::ChangesTaken`]. The branch of the task has the changes of the tasks
/// that it needs, as they were in these commits. Recorded with the worktree when the branch is
/// made, and with the commit to verify when it has got newer ones.
///
/// Also the data of [`Event::StartFound`], which is recorded right before the branch is made at
/// the start. So a daemon that is killed right after that leaves what the branch has. Alone, it
/// does not say that there is a branch.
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

/// The data of [`Event::UpdateConflicted`]. Newer changes of the earlier tasks, or of the base
/// branch, conflict with those of the task, so the branch did not get them. The agent of the
/// task can solve that.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateConflict {
    /// The commit of the task that conflicts.
    pub commit: String,
    /// What the branch is built on once the agent has merged the start of it.
    pub built_on: BuiltOn,
    /// The files in conflict, each on one line, because an agent is told them.
    #[serde(deserialize_with = "crate::github::files")]
    pub files: Vec<String>,
    /// The base branch, if Nook took that in by itself before the gates. `None` if somebody
    /// asked for the newer changes of the earlier tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<BaseBranch>,
    /// The other task, if Nook has this one [take it in](crate::taken_in) before the gates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_in: Option<TaskId>,
    /// If the branch has the merge already, but it is not solved in these files, the commit or the tree
    /// that has them so: with conflict markers, or as Git had left them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_in: Option<String>,
    /// Why Nook could not ask the agent to solve it before the gates, if a person may wonder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_asked: Option<String>,
}

impl UpdateConflict {
    /// Whether the branch has the merge already, but not solved.
    pub(crate) fn is_merged(&self) -> bool {
        self.left_in.is_some()
    }

    /// Whether Nook found it before the gates, when it took something in by itself.
    pub(crate) fn is_before_gates(&self) -> bool {
        self.base.is_some() || self.taken_in.is_some()
    }

    /// Names whose changes conflict, such as `main` or `task 1`.
    #[must_use]
    pub fn whose(&self) -> String {
        match (&self.base, self.taken_in) {
            (Some(base), _) => base.to_string(),
            (None, Some(task)) => format!("task {task}"),
            (None, None) => self.built_on.tasks(),
        }
    }

    /// Says what conflicts, on one line.
    #[must_use]
    pub fn describe(&self) -> String {
        let whose = self.whose();
        let files = self.files.join(", ");
        if self.is_merged() {
            format!("the last changes of {whose} are merged, but not solved in {files}")
        } else {
            format!("the last changes of {whose} conflict in {files}")
        }
    }
}

/// The data of [`Event::UpdatePrepared`], recorded when the checks of a task run with newer
/// changes of the earlier tasks, or of the base branch. Nook merged those with the commit of the
/// task, and the run moves the branch to the merge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Update {
    /// The commit of the task that was merged.
    pub commit: String,
    /// What the branch is built on once it has the update.
    pub built_on: BuiltOn,
    /// The merge.
    pub merged: String,
    /// The base branch, as in [`UpdateConflict::base`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<BaseBranch>,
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
            base: None,
        };
        let of_base = Update {
            base: Some("main".into()),
            ..update.clone()
        };
        vec![
            sample_recorded(35, Event::ChangesTaken(sample_built_on())),
            sample_recorded(36, Event::UpdatePrepared(Box::new(update))),
            sample_recorded(37, Event::UpdateConflicted(Box::new(sample_conflict()))),
            sample_recorded(76, Event::UpdatePrepared(Box::new(of_base))),
            sample_recorded(
                77,
                Event::UpdateConflicted(Box::new(sample_base_conflict())),
            ),
            sample_recorded(
                81,
                Event::UpdateConflicted(Box::new(sample_task_conflict())),
            ),
        ]
    }

    pub(crate) fn sample_conflict() -> UpdateConflict {
        UpdateConflict {
            commit: "c0ffee".to_owned(),
            built_on: sample_built_on(),
            files: vec!["src/lib.rs".to_owned()],
            base: None,
            taken_in: None,
            left_in: None,
            not_asked: None,
        }
    }

    pub(crate) fn sample_base_conflict() -> UpdateConflict {
        UpdateConflict {
            base: Some("main".into()),
            ..sample_conflict()
        }
    }

    pub(crate) fn sample_task_conflict() -> UpdateConflict {
        UpdateConflict {
            taken_in: TaskId::new(1),
            ..sample_conflict()
        }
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
}
