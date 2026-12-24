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
}

impl<O> Ended<O> {
    pub(super) fn new(task: Task, outcome: O, teardown_failure: Option<String>) -> Self {
        Self {
            worktree: task.worktree.clone(),
            task: Box::new(task.into()),
            outcome,
            teardown_failure,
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
