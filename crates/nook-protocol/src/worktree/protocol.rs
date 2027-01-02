use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[cfg(doc)]
use crate::protocol::Request;
use crate::status::TaskReport;
use crate::task::Task;
use crate::worktree::event::ChangesKept;

#[cfg(doc)]
use crate::worktree::{DropOutcome, Outcome};

/// The `O` is an [`Outcome`] or a [`DropOutcome`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ended<O> {
    pub task: Box<TaskReport>,
    pub worktree: PathBuf,
    pub outcome: O,
    /// Such as `the teardown exited with code 1, see its log`. The worktree is gone all the same.
    /// The reason of the task says it too.
    pub teardown_failure: Option<String>,
    /// Which files of the worktree could not be deleted, and why. The worktree is gone for Git all
    /// the same. Also names what Nook moved out of it and does not delete, see
    /// [`TaskDetails::kept_output`](crate::status::TaskDetails::kept_output).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
    /// What changed in the worktree after everything was committed. The history of the task has it
    /// too. Usually there is at most one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<ChangesKept>,
}

/// The worktree is gone all the same.
#[derive(Debug, Clone, Default)]
pub struct Problems {
    pub teardown_failure: Option<String>,
    pub left: Option<String>,
    pub kept: Vec<ChangesKept>,
}

impl Problems {
    pub fn add_left(&mut self, left: Option<String>) {
        let all = [self.left.take(), left].into_iter().flatten();
        self.left = all.reduce(|before, more| format!("{before}; {more}"));
    }

    /// Without what was [`kept`](Self::kept), of which the history has an entry of its own.
    pub fn details(&self) -> impl Iterator<Item = String> {
        [&self.teardown_failure, &self.left]
            .into_iter()
            .flatten()
            .cloned()
    }
}

impl<O> Ended<O> {
    pub fn new(task: Task, outcome: O, problems: Problems) -> Self {
        let Problems {
            teardown_failure,
            left,
            kept,
        } = problems;
        Self {
            worktree: task.worktree.clone(),
            task: Box::new(task.into()),
            outcome,
            teardown_failure,
            left,
            kept,
        }
    }

    /// What a person has to hear besides the outcome, each as a part of a sentence.
    pub fn remarks(&self) -> impl Iterator<Item = String> {
        let problems = self.teardown_failure.iter().chain(&self.left).cloned();
        problems.chain(self.kept.iter().map(ChangesKept::describe))
    }
}

#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::Ended;
    use crate::protocol::samples::Samples;
    use crate::protocol::samples::status::sample_task;
    use crate::protocol::{Request, Response};
    use crate::status::TaskReport;
    use crate::task::{TaskId, TaskState};
    use crate::worktree::{DropOutcome, KeptBecause, Outcome, event};

    fn sample_cleaned(outcome: Outcome) -> Response {
        Response::TaskCleaned(Ended {
            task: Box::new(TaskReport {
                state: TaskState::Cleaned,
                reason: outcome.to_string(),
                ..sample_task()
            }),
            worktree: "/n/worktrees/app/nook-7".into(),
            outcome,
            teardown_failure: None,
            left: None,
            kept: Vec::new(),
        })
    }

    fn sample_dropped(outcome: DropOutcome) -> Response {
        Response::TaskDropped(Ended {
            task: Box::new(TaskReport {
                state: TaskState::Dropped,
                reason: "superseded by task 9".to_owned(),
                ..sample_task()
            }),
            worktree: "/n/worktrees/app/nook-7".into(),
            outcome,
            teardown_failure: Some("the teardown exited with code 1, see its log".to_owned()),
            left: Some("nook could not delete /w/file: Operation not permitted".to_owned()),
            kept: vec![event::samples::sample_kept()],
        })
    }

    #[must_use]
    pub fn all() -> Samples {
        let mut responses = vec![
            sample_cleaned(Outcome::Cancelled),
            sample_cleaned(Outcome::BranchDeleted),
            sample_cleaned(Outcome::BranchKept(KeptBecause::Unmerged {
                base: "main".to_owned(),
            })),
            sample_cleaned(Outcome::BranchKept(KeptBecause::WorktreeNotFound)),
            sample_cleaned(Outcome::NothingFound),
            sample_cleaned(Outcome::Merged {
                branch_deleted: true,
            }),
            sample_dropped(DropOutcome::Cancelled),
            sample_dropped(DropOutcome::WorktreeRemoved { saved: None }),
            sample_dropped(DropOutcome::WorktreeRemoved {
                saved: Some("1f3c".to_owned()),
            }),
            sample_dropped(DropOutcome::NoWorktree),
        ];
        responses.extend(event::samples::all());
        Samples {
            requests: vec![
                Request::CleanTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    run: None,
                },
                Request::DropTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    run: None,
                    note: None,
                },
                Request::DropTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    run: None,
                    note: Some("superseded by task 9".to_owned()),
                },
            ],
            responses,
            ..Samples::default()
        }
    }
}
