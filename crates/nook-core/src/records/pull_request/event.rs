use nook_protocol::event::Event;

use crate::Error;
use crate::records::pull_request::{PullRequestState, PullRequestStatus};
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId, TaskState};

pub use nook_protocol::pull_request::event::*;

impl EventStore {
    pub fn record_pull_request(
        &mut self,
        id: TaskId,
        pull_request: PullRequest,
    ) -> Result<(), Error> {
        self.record(id, Event::PullRequestRecorded(pull_request))
    }

    /// `status` is what is left of the status after the push.
    pub(crate) fn record_push(
        &mut self,
        id: TaskId,
        pull_request: PullRequest,
        status: Option<PullRequestStatus>,
    ) -> Result<(), Error> {
        self.record_push_if(id, pull_request, status, |_| true)
            .map(drop)
    }

    /// Records it only if the task `may` get it as it is then. Returns whether it did.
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

    /// Records nothing if the task has been pushed since GitHub was asked.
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

    /// Records it only if `is_wanted`. `status` was made from what `task` says.
    ///
    /// Returns `false` and records nothing if something else became known meanwhile. The caller has
    /// to make the status anew from that, so that neither of the two is lost.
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

    /// Records nothing if the task has another commit by now, or is merged.
    pub(crate) fn record_merge_failed(
        &mut self,
        id: TaskId,
        failed: MergeFailed,
    ) -> Result<(), Error> {
        let commit = failed.commit.clone();
        self.record_if(id, vec![Event::MergeFailed(failed)], |task| {
            let status = task.pull_request_status.as_ref();
            let is_merged = status.is_some_and(|it| it.state == PullRequestState::Merged);
            !task.state.is_closed() && !is_merged && task.commit == Some(commit)
        })
    }

    /// Records nothing if the task is not Passed with that commit anymore.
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
