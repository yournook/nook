//! The Core Engine: what the daemon does with a command, independent of how
//! the command arrived.
//!
//! The engine knows nothing of sockets, connections or JSON lines. The daemon
//! reaches it through [`crate::protocol::Session`], and the TUI of a later
//! phase can call it directly.

use std::sync::Arc;

use crate::error::describe;
use crate::event::Verdict;
use crate::fix::Fault;
use crate::issue::Issue;
use crate::limit::GateLimit;
use crate::note_issue::IssueDraft;
use crate::pattern::PathPattern;
use crate::project::ProjectName;
use crate::protocol::{ErrorCode, Response};
use crate::pull_request::{MergeMethod, MergeTarget, Target};
use crate::scheduler::{NewTask, Scheduler, Work};
use crate::status::TaskReport;
use crate::subscription::Subscription;
use crate::task::{TaskId, TaskTitle};
use crate::terminal::{Attachment, TerminalSize};
use crate::usage::{Meter, Watcher};

/// A command that the engine runs once a client has done its handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Asks whether the engine is alive.
    Ping,
    /// Creates a task, as [`Scheduler::request`] does.
    Run {
        project: ProjectName,
        branch: Option<String>,
        agent: Option<String>,
        scope: Vec<PathPattern>,
        prompt: String,
        issue: Option<Issue>,
        title: Option<TaskTitle>,
    },
    /// Creates an interactive task, as [`Scheduler::request_interactive`] does.
    RunInteractive {
        project: ProjectName,
        branch: Option<String>,
        agent: Option<String>,
        scope: Vec<PathPattern>,
        prompt: Option<String>,
        issue: Option<Issue>,
        title: Option<TaskTitle>,
    },
    /// Ends the session of an interactive task, as [`Scheduler::finish_session`]
    /// does.
    FinishSession { project: ProjectName, task: TaskId },
    /// Counts what an interactive agent changed, as [`Scheduler::count_changes`]
    /// does.
    ShowChanges {
        project: ProjectName,
        task: TaskId,
        known: Option<u64>,
    },
    /// Waits for the end of a task, as [`Scheduler::wait`] does.
    Wait { project: ProjectName, task: TaskId },
    /// Interrupts a task, as [`Scheduler::interrupt`] does.
    Interrupt { project: ProjectName, task: TaskId },
    /// Stops an active task, as [`Scheduler::stop`] does.
    StopTask { project: ProjectName, task: TaskId },
    /// Lists the tasks of a project, as [`Scheduler::tasks`] does.
    ListTasks { project: ProjectName },
    /// Shows a task, as [`Scheduler::task_details`] does.
    ShowTask { project: ProjectName, task: TaskId },
    /// Cleans a task, as [`Scheduler::clean`] does.
    CleanTask { project: ProjectName, task: TaskId },
    /// Drops a task, as [`Scheduler::drop_task`] does.
    DropTask {
        project: ProjectName,
        task: TaskId,
        note: Option<String>,
    },
    /// Approves or rejects a task that needs review, as [`Scheduler::decide`]
    /// does.
    DecideTask {
        project: ProjectName,
        task: TaskId,
        verdict: Verdict,
    },
    /// Runs the checks of a task that has ended again, as [`Scheduler::recheck`]
    /// does.
    RecheckTask {
        project: ProjectName,
        task: TaskId,
        more_time: Vec<GateLimit>,
    },
    /// Runs the agent of a task that has ended again, as [`Scheduler::retry`] does.
    RetryTask {
        project: ProjectName,
        task: TaskId,
        prompt: Option<String>,
        agent: Option<String>,
    },
    /// Finds out what a fix would do, as [`Scheduler::plan_fix`] does.
    PlanFix { project: ProjectName, task: TaskId },
    /// Lets the agent fix what is wrong with a task, as [`Scheduler::fix`] does.
    FixTask {
        project: ProjectName,
        task: TaskId,
        faults: Vec<Fault>,
        prompt: String,
        agent: Option<String>,
    },
    /// Lists the open issues of the repository, as [`Scheduler::open_issues`] does.
    ListIssues { project: ProjectName },
    /// Reads one issue of the repository, as [`Scheduler::named_issue`] does.
    ReadIssue { project: ProjectName, number: u64 },
    /// Finds out what opening a pull request would do, as
    /// [`Scheduler::plan_pull_request`] does.
    PlanPullRequest { project: ProjectName, task: TaskId },
    /// Pushes a task and opens its pull request, as
    /// [`Scheduler::open_pull_request`] does.
    OpenPullRequest {
        project: ProjectName,
        task: TaskId,
        target: Target,
        title: String,
        draft: bool,
    },
    /// Finds out what merging a pull request would do, as [`Scheduler::plan_merge`] does.
    PlanMerge { project: ProjectName, task: TaskId },
    /// Merges the pull request of a task, as [`Scheduler::merge_pull_request`] does.
    MergePullRequest {
        project: ProjectName,
        task: TaskId,
        target: MergeTarget,
        method: MergeMethod,
    },
    /// Closes the pull request of a task without a merge, as
    /// [`Scheduler::close_pull_request`] does.
    ClosePullRequest {
        project: ProjectName,
        task: TaskId,
        number: u64,
        reason: Option<String>,
    },
    /// Drafts an issue from a note, as [`Scheduler::draft_issue`] does.
    DraftIssue {
        project: ProjectName,
        task: TaskId,
        run: Option<u32>,
    },
    /// Opens an issue that the user confirmed, as [`Scheduler::open_issue`] does.
    OpenIssue {
        project: ProjectName,
        task: TaskId,
        confirmed: IssueDraft,
    },
    /// Starts a conversation about a task that has stopped, as
    /// [`Scheduler::start_conversation`] does.
    StartConversation { project: ProjectName, task: TaskId },
    /// Asks for the usage of Claude Code now, as [`Engine::watch_usage`] then tells.
    RefreshUsage,
    /// Deletes the logs of closed tasks, as [`Scheduler::delete_logs`] does.
    DeleteLogs {
        project: ProjectName,
        task: Option<TaskId>,
    },
    /// Removes a project from nook, as [`Scheduler::remove_project`] does.
    RemoveProject { project: ProjectName },
}

/// Runs commands and returns their responses.
#[derive(Debug)]
pub struct Engine {
    scheduler: Scheduler,
    meter: Arc<Meter>,
}

impl Engine {
    /// An engine that runs its tasks with `scheduler`.
    #[must_use]
    pub fn new(scheduler: Scheduler) -> Self {
        Self {
            scheduler,
            meter: Arc::default(),
        }
    }

    /// An engine that has no project and no task.
    #[cfg(test)]
    pub(crate) fn idle() -> Self {
        Self::new(Scheduler::new(
            crate::paths::NookDir::new("/nonexistent"),
            Arc::default(),
            std::iter::empty::<(&str, &str)>().collect(),
        ))
    }

    /// The number of active tasks of every project: those in Preparing,
    /// Running, or Verifying.
    #[must_use]
    pub fn active_tasks(&self) -> u32 {
        self.scheduler.active_tasks()
    }

    /// Starts following the events of `project`, as [`Scheduler::subscribe`]
    /// does.
    ///
    /// # Errors
    ///
    /// Returns the response to send to the client if the subscription is
    /// refused.
    pub async fn subscribe(
        &self,
        project: ProjectName,
        after: Option<u64>,
    ) -> Result<Subscription, Response> {
        self.scheduler
            .subscribe(project, after)
            .await
            .map_err(|error| Response::error(ErrorCode::RequestFailed, describe(&error)))
    }

    /// Follows how much of the plan of Claude Code is used. It is found out only while
    /// someone does, and once the daemon runs.
    #[must_use]
    pub fn watch_usage(&self) -> Watcher {
        self.meter.watch()
    }

    /// What finds out the usage.
    pub(crate) fn meter(&self) -> &Arc<Meter> {
        &self.meter
    }

    /// Attaches a client to the session of a task, as [`Scheduler::attach`] does.
    ///
    /// # Errors
    ///
    /// Returns the response to send to the client if it is refused.
    pub async fn attach(
        &self,
        project: ProjectName,
        task: TaskId,
        size: TerminalSize,
    ) -> Result<Attachment, Response> {
        self.scheduler
            .attach(project, task, size)
            .await
            .map_err(|error| Response::error(ErrorCode::RequestFailed, describe(&error)))
    }

    /// Runs `command` and returns the response to send to the client.
    #[expect(clippy::too_many_lines, reason = "it has one arm for each command")]
    pub async fn handle(&self, command: Command) -> Response {
        let scheduler = &self.scheduler;
        let result = match command {
            Command::Ping => Ok(Response::Pong),
            Command::RefreshUsage => {
                self.meter.refresh();
                Ok(Response::RefreshRequested)
            }
            Command::Run {
                project,
                branch,
                agent,
                scope,
                prompt,
                issue,
                title,
            } => scheduler
                .request_new(
                    project,
                    NewTask {
                        branch,
                        agent,
                        scope,
                        work: Work::Prompt(prompt),
                        issue,
                        title,
                    },
                )
                .await
                .map(Response::from),
            Command::RunInteractive {
                project,
                branch,
                agent,
                scope,
                prompt,
                issue,
                title,
            } => scheduler
                .request_new(
                    project,
                    NewTask {
                        branch,
                        agent,
                        scope,
                        work: Work::Conversation(prompt),
                        issue,
                        title,
                    },
                )
                .await
                .map(Response::from),
            Command::FinishSession { project, task } => scheduler
                .finish_session(project, task)
                .await
                .map(|()| Response::FinishRequested),
            Command::ShowChanges {
                project,
                task,
                known,
            } => scheduler.changes_so_far(project, task, known).await.map(
                |(computation, changes)| Response::Changes {
                    computation,
                    changes,
                },
            ),
            Command::Wait { project, task } => {
                scheduler.wait(&project, task).await.map(Response::from)
            }
            Command::Interrupt { project, task } => scheduler
                .interrupt(project, task)
                .await
                .map(|()| Response::InterruptRequested),
            Command::StopTask { project, task } => {
                scheduler.stop(&project, task).await.map(Response::from)
            }
            Command::ListTasks { project } => {
                scheduler
                    .tasks(&project)
                    .await
                    .map(|tasks| Response::Tasks {
                        tasks: tasks.into_iter().map(TaskReport::from).collect(),
                    })
            }
            Command::ShowTask { project, task } => scheduler
                .task_details(&project, task)
                .await
                .map(|details| Response::TaskDetails(Box::new(details))),
            Command::CleanTask { project, task } => {
                scheduler.clean(project, task).await.map(Response::from)
            }
            Command::DropTask {
                project,
                task,
                note,
            } => scheduler
                .drop_task(project, task, note)
                .await
                .map(Response::from),
            Command::DecideTask {
                project,
                task,
                verdict,
            } => scheduler
                .decide(project, task, verdict)
                .await
                .map(Response::from),
            Command::RecheckTask {
                project,
                task,
                more_time,
            } => scheduler
                .recheck(project, task, more_time)
                .await
                .map(Response::from),
            Command::RetryTask {
                project,
                task,
                prompt,
                agent,
            } => scheduler
                .retry(project, task, prompt, agent)
                .await
                .map(Response::from),
            Command::PlanFix { project, task } => scheduler
                .plan_fix(project, task)
                .await
                .map(|plan| Response::FixPlan(Box::new(plan))),
            Command::FixTask {
                project,
                task,
                faults,
                prompt,
                agent,
            } => scheduler
                .fix(project, task, faults, prompt, agent)
                .await
                .map(Response::from),
            Command::ListIssues { project } => scheduler
                .open_issues(project)
                .await
                .map(Response::OpenIssues),
            Command::ReadIssue { project, number } => scheduler
                .named_issue(project, number)
                .await
                .map(Response::Issue),
            Command::PlanPullRequest { project, task } => scheduler
                .plan_pull_request(project, task)
                .await
                .map(Response::from),
            Command::OpenPullRequest {
                project,
                task,
                target,
                title,
                draft,
            } => scheduler
                .open_pull_request(project, task, target, title, draft)
                .await
                .map(Response::from),
            Command::PlanMerge { project, task } => scheduler
                .plan_merge(project, task)
                .await
                .map(|plan| Response::MergePlan(Box::new(plan))),
            Command::MergePullRequest {
                project,
                task,
                target,
                method,
            } => scheduler
                .merge_pull_request(project, task, target, method)
                .await
                .map(Response::from),
            Command::ClosePullRequest {
                project,
                task,
                number,
                reason,
            } => scheduler
                .close_pull_request(project, task, number, reason)
                .await
                .map(Response::from),
            Command::DraftIssue { project, task, run } => scheduler
                .draft_issue(project, task, run)
                .await
                .map(|draft| Response::IssueDraft(Box::new(draft))),
            Command::OpenIssue {
                project,
                task,
                confirmed,
            } => scheduler
                .open_issue(project, task, confirmed)
                .await
                .map(Response::IssueOpened),
            Command::StartConversation { project, task } => scheduler
                .start_conversation(project, task)
                .await
                .map(Response::from),
            Command::DeleteLogs { project, task } => scheduler
                .delete_logs(project, task)
                .await
                .map(|tasks| Response::LogsDeleted { tasks }),
            Command::RemoveProject { project } => scheduler
                .remove_project(project)
                .await
                .map(|()| Response::ProjectRemoved),
        };
        result.unwrap_or_else(|error| Response::error(ErrorCode::RequestFailed, describe(&error)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Engine};
    use crate::protocol::Response;

    #[tokio::test]
    async fn ping_returns_pong_without_a_socket() {
        assert_eq!(Engine::idle().handle(Command::Ping).await, Response::Pong);
    }
}
