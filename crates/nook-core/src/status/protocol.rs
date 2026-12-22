//! What a client sends to see the tasks of a project, and what it gets.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::project::ProjectName;
#[cfg(doc)]
use crate::protocol::Request;
use crate::protocol::Response;
use crate::scheduler::Scheduler;
use crate::status::TaskReport;
use crate::task::TaskId;

/// Lists the tasks of a project. It answers [`Response::Tasks`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListTasks {
    /// The project of the tasks.
    pub project: ProjectName,
}

impl ListTasks {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .tasks(&self.project)
            .await
            .map(|tasks| Response::Tasks(Tasks { tasks }))
    }
}

/// The answer to [`Request::ListTasks`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tasks {
    /// Every task of the project, ordered by ID.
    pub tasks: Vec<TaskReport>,
}

/// Asks for the results of a task. It answers [`Response::TaskDetails`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShowTask {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
}

impl ShowTask {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .task_details(&self.project, self.task)
            .await
            .map(|details| Response::TaskDetails(Box::new(details)))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::Duration;

    use super::{ListTasks, ShowTask, Tasks};
    use crate::check::event::samples::sample_result;
    use crate::commit::event::samples::sample_diff;
    use crate::event::{Decider, Decision, Verdict};
    use crate::fix::protocol::samples::sample_faults;
    use crate::issue::protocol::samples::sample_issue;
    use crate::judgment::event::samples::sample_signals;
    use crate::judgment::risk::event::samples::sample_risk;
    use crate::limit::GateLimit;
    use crate::note::LastMessage;
    use crate::note::event::samples::sample_note;
    use crate::note_issue::event::samples::sample_issue_opened;
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};
    use crate::pull_request::event::samples::{
        sample_pull_request, sample_push_failed, sample_status, sample_unreachable,
    };
    use crate::status::{
        AgentReport, CheckReport, StepLog, TaskDetails, TaskReport, UnfinishedCheck,
        UnfinishedState,
    };
    use crate::task::{TaskId, TaskState};

    pub(crate) fn sample_task() -> TaskReport {
        TaskReport {
            id: TaskId::new(7).unwrap(),
            branch: "nook/7".to_owned(),
            state: TaskState::Failed,
            reason: "checks failed: \"test\" exited with code 1".to_owned(),
            waiting_check: None,
            activity: None,
        }
    }

    fn sample_details() -> TaskDetails {
        TaskDetails {
            task: sample_task(),
            worktree: "/n/worktrees/app/nook-7".into(),
            agent: Some("plain".to_owned()),
            scope: vec!["src/**".parse().unwrap()],
            interactive: true,
            prompt: Some("fix it".to_owned()),
            agent_prompt: Some("/skill fix it".to_owned()),
            agent_runs: vec![AgentReport {
                run: 1,
                agent: Some("plain".to_owned()),
                prompt: Some("fix it".to_owned()),
                agent_prompt: Some("/skill fix it".to_owned()),
                fix: sample_faults(),
                last_message: Some(LastMessage {
                    text: "done".to_owned(),
                    is_cut: true,
                }),
                note: Some(sample_note()),
                issue: Some(sample_issue_opened().issue),
            }],
            commit: Some("c0ffee".to_owned()),
            runs: 2,
            back_in_run: Some(1),
            settled_in_run: Some(1),
            checks: vec![
                CheckReport {
                    step: "check-1".to_owned(),
                    run: 1,
                    command: None,
                    result: sample_result(),
                },
                CheckReport {
                    step: "run-2/check-1".to_owned(),
                    run: 2,
                    command: None,
                    result: sample_result(),
                },
            ],
            unfinished_checks: sample_unfinished(),
            limits: vec![GateLimit {
                name: "mutants".to_owned(),
                timeout: Duration::from_mins(90),
            }],
            risk: Some(sample_risk()),
            signals: sample_signals(),
            decision: Some(Decision {
                by: Decider::User,
                commit: "c0ffee".to_owned(),
                verdict: Verdict::Rejected {
                    reason: "the change is wrong".to_owned(),
                },
            }),
            diff: Some(sample_diff()),
            pull_request: Some(sample_pull_request()),
            pull_request_status: Some(sample_status()),
            pull_request_unreachable: Some(sample_unreachable()),
            push_failed: Some(sample_push_failed()),
            issue: Some(sample_issue()),
            logs: vec![
                StepLog {
                    step: "check-1".to_owned(),
                    run: 1,
                    name: "test".to_owned(),
                    ended: true,
                    stdout: "/n/projects/app/logs/7/check-1.stdout".into(),
                    stderr: "/n/projects/app/logs/7/check-1.stderr".into(),
                },
                StepLog {
                    step: "run-2/check-1".to_owned(),
                    run: 2,
                    name: "test".to_owned(),
                    ended: true,
                    stdout: "/n/projects/app/logs/7/run-2/check-1.stdout".into(),
                    stderr: "/n/projects/app/logs/7/run-2/check-1.stderr".into(),
                },
            ],
        }
    }

    /// One check in every state.
    fn sample_unfinished() -> Vec<UnfinishedCheck> {
        let states = [
            UnfinishedState::Running,
            UnfinishedState::Stopped,
            UnfinishedState::Waiting,
            UnfinishedState::ToCome,
            UnfinishedState::DidNotRun,
        ];
        let checks = states.into_iter().zip(2..);
        checks
            .map(|(state, number)| UnfinishedCheck {
                step: format!("run-2/check-{number}"),
                run: 2,
                name: format!("gate {number}"),
                state,
            })
            .collect()
    }

    pub(crate) fn all() -> Samples {
        Samples {
            requests: vec![
                Request::ListTasks(ListTasks {
                    project: "app".parse().unwrap(),
                }),
                Request::ShowTask(ShowTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                }),
            ],
            responses: vec![
                Response::Tasks(Tasks {
                    tasks: vec![sample_task()],
                }),
                Response::TaskDetails(Box::new(sample_details())),
            ],
            ..Samples::default()
        }
    }
}
