//! What is recorded about the issue of a task while the project follows its label.

use serde::{Deserialize, Serialize};

use super::Issue;
use super::known::KnownIssueState;
use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
use crate::task::{Task, TaskId};

/// The data of [`Event::IssueChanged`]. The issue of a task is not on GitHub any more as it
/// was when the task got it. The default is that nothing has changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueChange {
    /// Whether it is open.
    pub state: KnownIssueState,
    /// Whether it has lost the label since the task was created. This stays if it gets the
    /// label again, which then makes another task.
    pub lost_label: bool,
    /// Whether its title or its text is another one than that of the task.
    pub has_new_text: bool,
}

impl IssueChange {
    /// What the user has to know, or `None` if nothing has changed.
    #[must_use]
    pub fn describe(self) -> Option<String> {
        let state = match self.state {
            KnownIssueState::Open => None,
            KnownIssueState::Closed => Some("it was closed"),
            KnownIssueState::Gone => Some("it was deleted or moved"),
        };
        let label = self.lost_label.then_some("it lost the label");
        let text = { self.has_new_text }
            .then_some("its title or text changed, and the task goes on with the old one");
        let changes: Vec<_> = [state, label, text].into_iter().flatten().collect();
        (!changes.is_empty()).then(|| changes.join("; "))
    }
}

impl EventStore {
    /// Records what became of the issue of a task.
    pub(crate) fn record_issue_change(
        &mut self,
        id: TaskId,
        change: IssueChange,
    ) -> Result<(), Error> {
        self.record(id, Event::IssueChanged(change))
    }

    /// Gives a task the `issue` as it is now, unless the task has started meanwhile.
    pub(crate) fn update_issue(&mut self, id: TaskId, issue: Issue) -> Result<(), Error> {
        self.record_if(
            id,
            vec![Event::IssueUpdated(issue)],
            Task::has_never_started,
        )
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::IssueChange;
    use crate::event::Event;
    use crate::issue::known::KnownIssueState;
    use crate::protocol::Response;
    use crate::protocol::samples::issue::sample_issue;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn sample_change() -> IssueChange {
        IssueChange {
            state: KnownIssueState::Closed,
            lost_label: true,
            has_new_text: true,
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        vec![
            sample_recorded(31, Event::IssueChanged(sample_change())),
            sample_recorded(32, Event::IssueUpdated(sample_issue())),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::IssueChange;
    use super::samples::sample_change;
    use crate::issue::known::KnownIssueState;

    #[test]
    fn every_change_of_an_issue_is_told() {
        assert_eq!(IssueChange::default().describe(), None);
        let all = "it was closed; it lost the label; \
                   its title or text changed, and the task goes on with the old one";
        assert_eq!(sample_change().describe().as_deref(), Some(all));
        let gone = IssueChange {
            state: KnownIssueState::Gone,
            ..IssueChange::default()
        };
        assert_eq!(gone.describe().as_deref(), Some("it was deleted or moved"));
    }
}
