//! What a client sends to clean or drop a task, and what it gets.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[cfg(doc)]
use crate::protocol::Request;
use crate::status::TaskReport;
use crate::task::Task;
#[cfg(doc)]
use crate::worktree::{DropOutcome, Outcome};

/// The answer to [`Request::CleanTask`], with an [`Outcome`], and to
/// [`Request::DropTask`], with a [`DropOutcome`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ended<O> {
    /// The task after it became Cleaned or Dropped.
    pub task: Box<TaskReport>,
    /// The worktree directory that was recorded for the task.
    pub worktree: PathBuf,
    /// What happened to the worktree and the branch.
    pub outcome: O,
    /// Why the teardown did not succeed, such as `the teardown exited with code 1, see its
    /// log`. The worktree is gone all the same. The reason of the task says it too.
    pub teardown_failure: Option<String>,
    /// Which files of the worktree could not be deleted, and why, such as `Nook could not delete
    /// /w/file: Operation not permitted`. The worktree is gone for Git all the same. Also names
    /// what Nook moved out of the worktree and does not delete, see
    /// [`TaskDetails::kept_output`](crate::status::TaskDetails::kept_output). The reason of the
    /// task says it too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
}

/// What did not go well when a worktree was removed, which is gone all the same.
#[derive(Debug, Clone, Default)]
pub(super) struct Problems {
    pub(super) teardown_failure: Option<String>,
    pub(super) left: Option<String>,
}

impl Problems {
    /// Adds what else could not be deleted.
    pub(super) fn add_left(&mut self, left: Option<String>) {
        let all = [self.left.take(), left].into_iter().flatten();
        self.left = all.reduce(|before, more| format!("{before}; {more}"));
    }

    /// Each problem, for the reason of the task.
    pub(super) fn details(&self) -> impl Iterator<Item = String> {
        [&self.teardown_failure, &self.left]
            .into_iter()
            .flatten()
            .cloned()
    }
}

impl<O> Ended<O> {
    pub(super) fn new(task: Task, outcome: O, problems: Problems) -> Self {
        let Problems {
            teardown_failure,
            left,
        } = problems;
        Self {
            worktree: task.worktree.clone(),
            task: Box::new(task.into()),
            outcome,
            teardown_failure,
            left,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_that_is_left_is_named() {
        let cases = [
            (None, None, None),
            (Some("a"), None, Some("a")),
            (None, Some("b"), Some("b")),
            (Some("a"), Some("b"), Some("a; b")),
        ];
        for (before, more, expected) in cases {
            let mut problems = Problems {
                left: before.map(str::to_owned),
                ..Problems::default()
            };
            problems.add_left(more.map(str::to_owned));
            assert_eq!(problems.left.as_deref(), expected);
        }
    }
}

#[cfg(test)]
pub(crate) mod samples {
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
            left: Some("Nook could not delete /w/file: Operation not permitted".to_owned()),
        })
    }

    /// Has every outcome of a cleaning.
    pub(crate) fn all() -> Samples {
        let mut responses = vec![
            sample_cleaned(Outcome::Cancelled),
            sample_cleaned(Outcome::BranchDeleted),
            sample_cleaned(Outcome::BranchKept(KeptBecause::Unmerged {
                base: "main".to_owned(),
            })),
            sample_cleaned(Outcome::BranchKept(KeptBecause::WorktreeNotFound)),
            sample_cleaned(Outcome::NothingFound),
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
                },
                Request::DropTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    note: None,
                },
                Request::DropTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    note: Some("superseded by task 9".to_owned()),
                },
            ],
            responses,
            ..Samples::default()
        }
    }
}
