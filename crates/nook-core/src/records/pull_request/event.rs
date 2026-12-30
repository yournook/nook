//! Recording the pull request of a task in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::records::pull_request::PullRequestStatus;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId, TaskState};

pub use nook_protocol::pull_request::event::*;

impl EventStore {
    /// Records the pull request that has the changes of a task.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_pull_request(
        &mut self,
        id: TaskId,
        pull_request: PullRequest,
    ) -> Result<(), Error> {
        self.record(id, Event::PullRequestRecorded(pull_request))
    }

    /// Records the pull request that a commit of a task was pushed to, and what is left
    /// of its `status` after that.
    pub(crate) fn record_push(
        &mut self,
        id: TaskId,
        pull_request: PullRequest,
        status: Option<PullRequestStatus>,
    ) -> Result<(), Error> {
        self.record_push_if(id, pull_request, status, |_| true)
            .map(drop)
    }

    /// Like [`record_push`](Self::record_push), if the task `may` get it as it is then. Returns
    /// whether it did.
    pub(crate) fn record_push_if(
        &mut self,
        id: TaskId,
        pull_request: PullRequest,
        status: Option<PullRequestStatus>,
        may: impl FnOnce(&Task) -> bool,
    ) -> Result<bool, Error> {
        let status = status.map(|status| Event::PullRequestObserved(Box::new(status)));
        let events: Vec<Event> = [Event::PullRequestRecorded(pull_request)]
            .into_iter()
            .chain(status)
            .collect();
        let mut is_recorded = false;
        self.record_if(id, events, |now| {
            is_recorded = may(now);
            is_recorded
        })?;
        Ok(is_recorded)
    }

    /// Records what GitHub said about `pull_request`, or that it does not answer, unless
    /// the task has been pushed since it was asked.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_about_pull_request(
        &mut self,
        id: TaskId,
        pull_request: &PullRequest,
        event: Event,
    ) -> Result<(), Error> {
        self.record_if(id, vec![event], |task| {
            task.pull_request.as_ref() == Some(pull_request)
        })
    }

    /// Records the new `status` of the pull request of `task`, which was made from what `task`
    /// says about it, if `is_wanted` then.
    ///
    /// Returns `false` and records nothing if something else became known about the pull
    /// request meanwhile. The caller has to make the status anew from that, so that neither
    /// of the two is lost.
    pub(crate) fn record_pull_request_status(
        &mut self,
        task: &Task,
        status: PullRequestStatus,
        is_wanted: impl FnOnce() -> bool,
    ) -> Result<bool, Error> {
        let event = Event::PullRequestObserved(Box::new(status));
        let mut is_up_to_date = false;
        self.record_if(task.id, vec![event], |now| {
            is_up_to_date = now.pull_request == task.pull_request
                && now.pull_request_status == task.pull_request_status
                && now.pull_request_unreachable == task.pull_request_unreachable
                && now.state.is_closed() == task.state.is_closed();
            is_up_to_date && is_wanted()
        })?;
        Ok(is_up_to_date)
    }

    /// Records that Nook could not push a task on its own, unless the task is not Passed
    /// with that commit anymore.
    pub(crate) fn record_push_failed(
        &mut self,
        id: TaskId,
        failed: PushFailed,
    ) -> Result<(), Error> {
        let commit = failed.commit.clone();
        self.record_if(id, vec![Event::PushFailed(failed)], |task| {
            task.state == TaskState::Passed && task.commit == Some(commit)
        })
    }
}

#[cfg(test)]
mod tests;
