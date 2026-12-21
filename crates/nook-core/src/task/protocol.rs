//! What a client sends to start a task, to wait for it, and to stop it.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::issue::Issue;
use crate::pattern::PathPattern;
use crate::project::ProjectName;
#[cfg(doc)]
use crate::protocol::Request;
use crate::protocol::Response;
use crate::scheduler::{NewTask, Scheduler, Work};
use crate::task::{TaskId, TaskTitle};

/// Creates a task. It answers [`Response::Task`] without waiting for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    /// The project to run the task in.
    pub project: ProjectName,
    /// The branch to create for the task. If it is missing, the daemon chooses a
    /// free name after the title of the issue, or names the branch after the ID of
    /// the task if there is no issue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The name of a configured agent, or the default one if missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The files that the task is expected to change. A change of another one
    /// makes its risk high. Nothing is judged if it is missing or empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<PathPattern>,
    /// What the user wrote.
    pub prompt: String,
    /// The issue that the user started the task from, as they read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<Issue>,
    /// The title of the pull request and the commits, or the first line of the
    /// prompt if missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<TaskTitle>,
}

impl Run {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .request_new(
                self.project,
                NewTask {
                    branch: self.branch,
                    agent: self.agent,
                    scope: self.scope,
                    work: Work::Prompt(self.prompt),
                    issue: self.issue,
                    title: self.title,
                },
            )
            .await
            .map(Response::from)
    }
}

/// Creates a task whose agent the user talks to on a terminal. It answers
/// [`Response::Task`] without waiting for it. [`Request::Attach`] gives access
/// to the terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunInteractive {
    /// The project to run the task in.
    pub project: ProjectName,
    /// The branch to create for the task. If it is missing, the daemon chooses a
    /// free name after the title of the issue, or names the branch after the ID of
    /// the task if there is no issue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The name of a configured agent, or the default one if missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The same as for [`Request::Run`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<PathPattern>,
    /// What the user wrote, or nothing if the agent starts without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// The issue that the user started the task from, as they read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<Issue>,
    /// The title of the pull request and the commits, or the first line of the
    /// prompt if missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<TaskTitle>,
}

impl RunInteractive {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .request_new(
                self.project,
                NewTask {
                    branch: self.branch,
                    agent: self.agent,
                    scope: self.scope,
                    work: Work::Conversation(self.prompt),
                    issue: self.issue,
                    title: self.title,
                },
            )
            .await
            .map(Response::from)
    }
}

/// Waits until a task has ended. It answers [`Response::Task`] then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wait {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
}

impl Wait {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .wait(&self.project, self.task)
            .await
            .map(Response::from)
    }
}

/// Interrupts an active task and cancels a queued one. It answers
/// [`Response::InterruptRequested`]. The task may still be stopping then, or
/// may have ended before the request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interrupt {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
}

impl Interrupt {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .interrupt(self.project, self.task)
            .await
            .map(|()| Response::InterruptRequested)
    }
}

/// Stops an active task and waits until it has ended. It answers
/// [`Response::Task`] then. It is refused if the task is queued or has
/// ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopTask {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
}

impl StopTask {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .stop(&self.project, self.task)
            .await
            .map(Response::from)
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{Interrupt, Run, RunInteractive, StopTask, Wait};
    use crate::issue::protocol::samples::sample_issue;
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};
    use crate::status::protocol::samples::sample_task;
    use crate::task::{TaskId, event};

    pub(crate) fn all() -> Samples {
        let mut responses = vec![Response::Task(sample_task()), Response::InterruptRequested];
        responses.extend(event::samples::all());
        Samples {
            requests: vec![
                Request::Run(Run {
                    project: "app".parse().unwrap(),
                    branch: Some("feature/x".to_owned()),
                    agent: Some("plain".to_owned()),
                    scope: vec!["src/**".parse().unwrap()],
                    prompt: "fix \"it\"\nnow".to_owned(),
                    issue: Some(sample_issue()),
                    title: Some("Fix \"it\"".parse().unwrap()),
                }),
                Request::RunInteractive(RunInteractive {
                    project: "app".parse().unwrap(),
                    branch: Some("feature/x".to_owned()),
                    agent: Some("plain".to_owned()),
                    scope: vec!["src/**".parse().unwrap()],
                    prompt: Some("fix it".to_owned()),
                    issue: Some(sample_issue()),
                    title: Some("Fix \"it\"".parse().unwrap()),
                }),
                Request::RunInteractive(RunInteractive {
                    project: "app".parse().unwrap(),
                    branch: None,
                    agent: None,
                    scope: Vec::new(),
                    prompt: None,
                    issue: None,
                    title: None,
                }),
                Request::Wait(Wait {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                }),
                Request::Interrupt(Interrupt {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                }),
                Request::StopTask(StopTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                }),
            ],
            responses,
            ..Samples::default()
        }
    }
}
