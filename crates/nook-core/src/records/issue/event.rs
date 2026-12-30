//! Recording the issue of a task while the project follows its label in the event store.

use nook_protocol::event::Event;

use super::Issue;
use crate::Error;
use crate::records::queue::Priority;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};

pub use nook_protocol::issue::event::*;

impl EventStore {
    /// Records what became of the issue `number` of a task, unless its file has given the task
    /// another one meanwhile.
    ///
    /// The methods below need no such check. They change only a task that a label made, and such a
    /// task is never from a file.
    pub(crate) fn record_issue_change(
        &mut self,
        id: TaskId,
        number: u64,
        change: IssueChange,
    ) -> Result<(), Error> {
        self.record_if(id, vec![Event::IssueChanged(change)], |task| {
            task.issue_number() == Some(number)
        })
    }

    /// Gives a task the `issue` as it is now, unless the task has started or a person has changed
    /// what it is asked meanwhile.
    pub(crate) fn update_issue(&mut self, id: TaskId, issue: Issue) -> Result<(), Error> {
        self.record_if(id, vec![Event::IssueUpdated(issue)], |task| {
            task.never_ran() && !task.has_own_prompt
        })
    }

    /// Gives a task the `priority` that the labels of its issue mean, unless the task has
    /// started or a person has set its priority meanwhile.
    pub(crate) fn record_label_priority(
        &mut self,
        id: TaskId,
        priority: Priority,
    ) -> Result<(), Error> {
        let changed = Event::PriorityChanged(PriorityChanged { priority });
        self.record_if(id, vec![changed], Task::follows_priority)
    }
}
