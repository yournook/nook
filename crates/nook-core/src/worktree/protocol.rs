//! What a client sends to clean or drop a task, and what it gets.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::project::ProjectName;
#[cfg(doc)]
use crate::protocol::Request;
use crate::protocol::Response;
use crate::scheduler::Scheduler;
use crate::status::TaskReport;
use crate::task::TaskId;
use crate::worktree::{Cleaned, DropOutcome, Dropped, Outcome};

/// Removes the worktree of a finished task, and its branch if that is
/// merged, or cancels a queued task. It answers [`Response::TaskCleaned`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanTask {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
}

impl CleanTask {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .clean(self.project, self.task)
            .await
            .map(Response::from)
    }
}

/// The answer to [`Request::CleanTask`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCleaned {
    /// The task after it became Cleaned.
    pub task: Box<TaskReport>,
    /// The worktree directory that was recorded for the task.
    pub worktree: PathBuf,
    /// What happened to the worktree and the branch.
    pub outcome: Outcome,
}

impl From<Cleaned> for Response {
    fn from(cleaned: Cleaned) -> Self {
        Self::TaskCleaned(TaskCleaned {
            worktree: cleaned.task.worktree.clone(),
            task: Box::new(cleaned.task.into()),
            outcome: cleaned.outcome,
        })
    }
}

/// Gives up a task that is queued or has ended: removes its worktree and keeps
/// its branch, with what was not committed yet. It answers
/// [`Response::TaskDropped`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DropTask {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
    /// Why, if the user wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl DropTask {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .drop_task(self.project, self.task, self.note)
            .await
            .map(Response::from)
    }
}

/// The answer to [`Request::DropTask`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDropped {
    /// The task after it became Dropped.
    pub task: Box<TaskReport>,
    /// The worktree directory that was recorded for the task.
    pub worktree: PathBuf,
    /// What happened to the worktree.
    pub outcome: DropOutcome,
}

impl From<Dropped> for Response {
    fn from(dropped: Dropped) -> Self {
        Self::TaskDropped(TaskDropped {
            worktree: dropped.task.worktree.clone(),
            task: Box::new(dropped.task.into()),
            outcome: dropped.outcome,
        })
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{CleanTask, DropTask, TaskCleaned, TaskDropped};
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};
    use crate::status::TaskReport;
    use crate::status::protocol::samples::sample_task;
    use crate::task::{TaskId, TaskState};
    use crate::worktree::{DropOutcome, KeptBecause, Outcome, event};

    fn sample_cleaned(outcome: Outcome) -> Response {
        Response::TaskCleaned(TaskCleaned {
            task: Box::new(TaskReport {
                state: TaskState::Cleaned,
                reason: outcome.to_string(),
                ..sample_task()
            }),
            worktree: "/n/worktrees/app/nook-7".into(),
            outcome,
        })
    }

    fn sample_dropped(outcome: DropOutcome) -> Response {
        Response::TaskDropped(TaskDropped {
            task: Box::new(TaskReport {
                state: TaskState::Dropped,
                reason: "superseded by task 9".to_owned(),
                ..sample_task()
            }),
            worktree: "/n/worktrees/app/nook-7".into(),
            outcome,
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
                Request::CleanTask(CleanTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                }),
                Request::DropTask(DropTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    note: None,
                }),
                Request::DropTask(DropTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    note: Some("superseded by task 9".to_owned()),
                }),
            ],
            responses,
            ..Samples::default()
        }
    }
}
