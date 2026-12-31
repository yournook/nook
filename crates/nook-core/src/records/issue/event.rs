use nook_protocol::event::Event;

use super::Issue;
use crate::Error;
use crate::records::queue::Priority;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};

pub use nook_protocol::issue::event::*;

impl EventStore {
    pub(crate) fn record_issue_change(
        &mut self,
        id: TaskId,
        change: IssueChange,
    ) -> Result<(), Error> {
        self.record(id, Event::IssueChanged(change))
    }

    /// Changes nothing if the task has started or a person has changed what it is asked.
    pub(crate) fn update_issue(&mut self, id: TaskId, issue: Issue) -> Result<(), Error> {
        self.record_if(id, vec![Event::IssueUpdated(issue)], |task| {
            task.never_ran() && !task.has_own_prompt
        })
    }

    /// Changes nothing if the task has started or a person has set its priority.
    pub(crate) fn record_label_priority(
        &mut self,
        id: TaskId,
        priority: Priority,
    ) -> Result<(), Error> {
        let changed = Event::PriorityChanged(PriorityChanged { priority });
        self.record_if(id, vec![changed], Task::follows_priority)
    }
}
