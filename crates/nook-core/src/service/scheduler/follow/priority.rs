//! The priority that the labels of an issue give its task. Once a person has set the priority of a
//! task, or the task has started, the labels do not change it anymore.

use super::Round;
use crate::Error;
use crate::records::config::IssueLabels;
use crate::records::issue::known::KnownIssue;
use crate::records::queue::Priority;
use crate::records::task::Task;

pub(super) fn priority_of(issue: &KnownIssue, labels: &IssueLabels) -> Priority {
    if issue.has_label(&labels.urgent) {
        Priority::Urgent
    } else if issue.has_label(&labels.low) {
        Priority::Low
    } else {
        Priority::Normal
    }
}

impl Round<'_> {
    /// Changes nothing if `task` does not follow the labels anymore.
    pub(super) fn follow_priority(
        &mut self,
        task: Task,
        issue: &KnownIssue,
        labels: &IssueLabels,
    ) -> Result<Task, Error> {
        let priority = priority_of(issue, labels);
        if !task.follows_priority() || priority == task.priority {
            return Ok(task);
        }
        self.store.record_label_priority(task.id, priority)?;
        self.store.task(task.id)
    }
}
