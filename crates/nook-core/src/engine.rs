//! The Core Engine: what the daemon does with a request, independent of how
//! the request arrived.
//!
//! The engine knows nothing of sockets, connections or JSON lines. The daemon
//! reaches it through [`crate::protocol::Session`], and the TUI of a later
//! phase can call it directly.

use std::sync::Arc;

use crate::error::describe;
use crate::protocol::{ErrorCode, Reply, Request, Response, hello};
use crate::scheduler::Scheduler;
use crate::usage::{self, Meter};

/// Runs requests and returns their replies.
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

    /// What finds out the usage.
    pub(crate) fn meter(&self) -> &Arc<Meter> {
        &self.meter
    }

    /// Does what `request` asks, and returns the reply for the client. What that is, is next
    /// to the code of each feature.
    pub async fn handle(&self, request: Request) -> Reply {
        let scheduler = &self.scheduler;
        let result = match request {
            // These take over the connection, or answer without the scheduler.
            Request::Hello { protocol } => Ok(hello(self, protocol)),
            Request::Ping => Ok(Response::Pong),
            Request::Subscribe(request) => return request.handle(scheduler).await,
            Request::Attach(request) => return request.handle(scheduler).await,
            Request::WatchUsage => return usage::protocol::watch(&self.meter),
            Request::RefreshUsage => Ok(usage::protocol::refresh(&self.meter)),
            // One line for each other request.
            Request::Run(request) => request.handle(scheduler).await,
            Request::RunInteractive(request) => request.handle(scheduler).await,
            Request::FinishSession(request) => request.handle(scheduler).await,
            Request::ShowChanges(request) => request.handle(scheduler).await,
            Request::Wait(request) => request.handle(scheduler).await,
            Request::Interrupt(request) => request.handle(scheduler).await,
            Request::StopTask(request) => request.handle(scheduler).await,
            Request::ListTasks(request) => request.handle(scheduler).await,
            Request::ShowTask(request) => request.handle(scheduler).await,
            Request::CleanTask(request) => request.handle(scheduler).await,
            Request::DropTask(request) => request.handle(scheduler).await,
            Request::DecideTask(request) => request.handle(scheduler).await,
            Request::RecheckTask(request) => request.handle(scheduler).await,
            Request::RetryTask(request) => request.handle(scheduler).await,
            Request::PlanFix(request) => request.handle(scheduler).await,
            Request::FixTask(request) => request.handle(scheduler).await,
            Request::ListIssues(request) => request.handle(scheduler).await,
            Request::ReadIssue(request) => request.handle(scheduler).await,
            Request::PlanPullRequest(request) => request.handle(scheduler).await,
            Request::OpenPullRequest(request) => request.handle(scheduler).await,
            Request::PlanMerge(request) => request.handle(scheduler).await,
            Request::MergePullRequest(request) => request.handle(scheduler).await,
            Request::ClosePullRequest(request) => request.handle(scheduler).await,
            Request::DraftIssue(request) => request.handle(scheduler).await,
            Request::OpenIssue(request) => request.handle(scheduler).await,
            Request::StartConversation(request) => request.handle(scheduler).await,
            Request::DeleteLogs(request) => request.handle(scheduler).await,
            Request::RemoveProject(request) => request.handle(scheduler).await,
        };
        Reply::One(
            result.unwrap_or_else(|error| {
                Response::error(ErrorCode::RequestFailed, describe(&error))
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Engine;
    use crate::protocol::{Reply, Request, Response};

    #[tokio::test]
    async fn ping_returns_pong_without_a_socket() {
        let reply = Engine::idle().handle(Request::Ping).await;
        assert!(matches!(reply, Reply::One(Response::Pong)), "{reply:?}");
    }
}
