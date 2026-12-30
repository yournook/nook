//! What is recorded when the file that a task comes from says something else about it.
//! `Scheduler::request_all` records it in one step with everything else that the file changes.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::FromFile;
use crate::issue::Issue;
use crate::pattern::PathPattern;
use crate::task::{Task, TaskTitle};

/// The data of [`Event::Replanned`](crate::event::Event::Replanned). The file says something
/// else about a task that has not started, or does not have it anymore. Everything is here as it
/// is from then on, also what stayed the same. The priority, what the task waits for, and its
/// agent are in the [`Rescheduled`](crate::event::Rescheduled) that is recorded too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replanned {
    /// `None` if the file does not have the task anymore. It is dropped then, and an entry that
    /// gets its name later is another task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_file: Option<Box<FromFile>>,
    /// All of it, with the text of the issue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<Issue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<TaskTitle>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<PathPattern>,
    /// The name of the branch, which does not exist yet.
    pub branch: String,
    /// The directory of the worktree, which does not exist either.
    pub worktree: PathBuf,
}

impl Replanned {
    /// `task` as it is, but with nothing that says that it is from a file.
    #[must_use]
    pub fn without_file(task: &Task) -> Self {
        Self {
            from_file: None,
            prompt: task.prompt.clone(),
            issue: task.issue.clone(),
            title: task.given_title.clone(),
            scope: task.scope.clone(),
            branch: task.branch.clone(),
            worktree: task.worktree.clone(),
        }
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::Replanned;
    use crate::event::Event;
    use crate::file_plan::FromFile;
    use crate::protocol::Response;
    use crate::protocol::samples::issue::sample_issue;
    use crate::protocol::samples::sample_recorded;
    use crate::scheduler::PlannedTask;

    #[must_use]
    pub fn sample_from_file() -> Box<FromFile> {
        Box::new(FromFile {
            path: "plans/app.toml".to_owned(),
            round: 2,
            entry: PlannedTask {
                name: Some("api".to_owned()),
                prompt: Some("Use the table".to_owned()),
                ..PlannedTask::default()
            },
        })
    }

    #[must_use]
    pub fn sample_replanned() -> Replanned {
        Replanned {
            from_file: Some(sample_from_file()),
            prompt: Some("Use the table".to_owned()),
            issue: Some(sample_issue()),
            title: Some("Fix \"it\"".parse().unwrap()),
            scope: vec!["src/**".parse().unwrap()],
            branch: "feature/x".to_owned(),
            worktree: "/n/worktrees/app/feature-x".into(),
        }
    }

    #[must_use]
    pub fn all() -> Vec<Response> {
        let replanned = Box::new(sample_replanned());
        vec![sample_recorded(42, Event::Replanned(replanned))]
    }
}
