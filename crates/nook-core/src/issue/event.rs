//! What is recorded about the issue of a task while the project follows its label.

use serde::{Deserialize, Serialize};

use super::Issue;
use super::known::{IssueRef, KnownIssueState};
use crate::Error;
use crate::dependency::Blocker;
use crate::event::Event;
use crate::queue::Priority;
use crate::store::EventStore;
use crate::task::{Task, TaskId};

/// The data of [`Event::IssueChanged`]. The issue of a task is not on GitHub any more as it
/// was when the task got it. The default is that nothing has changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueChange {
    /// Whether it is open.
    pub state: KnownIssueState,
    /// Whether it has lost the label since the task was created. This stays if it gets the
    /// label again, which then makes another task.
    pub lost_label: bool,
    /// Whether its title or its text is another one than that of the task.
    pub has_new_text: bool,
    /// The issues that block it only since the task started, which does not wait for them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_blockers: Vec<IssueRef>,
    /// The issues that blocked it when the task started and do not any more.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lost_blockers: Vec<IssueRef>,
    /// Whether the task was dropped before it started because nobody has agreed to the new
    /// text. The issue gets another task once a person has.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_agreement: bool,
}

/// The data of [`Event::BlockersChanged`]. Other issues than before block that of a task that
/// has not started, or something became of one of them. All of them are here as they are from
/// then on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockersChanged {
    /// The issues, see [`Task::blocked_by`].
    pub blocked_by: Vec<Blocker>,
}

/// The data of [`Event::PriorityChanged`]. The labels of the issue of a task that has not
/// started give the task another priority than before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriorityChanged {
    /// The priority from then on, see [`Task::priority`].
    pub priority: Priority,
}

impl IssueChange {
    /// What the user has to know, or `None` if nothing has changed.
    #[must_use]
    pub fn describe(&self) -> Option<String> {
        let state = match self.state {
            KnownIssueState::Open => None,
            KnownIssueState::Closed => Some("it was closed"),
            KnownIssueState::NotPlanned => Some("it was closed as not planned"),
            KnownIssueState::Gone => Some("it was deleted or moved"),
        };
        let label = self.lost_label.then_some("it lost the label");
        let text = { self.has_new_text }
            .then_some("its title or text changed, and the task goes on with the old one");
        let names = |issues: &[IssueRef]| {
            let names: Vec<_> = issues.iter().map(ToString::to_string).collect();
            (!names.is_empty()).then(|| names.join(", "))
        };
        let new = names(&self.new_blockers)
            .map(|new| format!("it is blocked by {new} now, and the task does not wait for that"));
        let lost =
            names(&self.lost_blockers).map(|lost| format!("it is not blocked by {lost} any more"));
        let changes: Vec<_> = { [state, label, text].into_iter().flatten() }
            .map(str::to_owned)
            .chain(new)
            .chain(lost)
            .collect();
        (!changes.is_empty()).then(|| changes.join("; "))
    }
}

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

#[cfg(test)]
pub(crate) mod samples {
    use super::{BlockersChanged, IssueChange, PriorityChanged};
    use crate::dependency::{Blocker, BlockerStatus};
    use crate::event::Event;
    use crate::issue::known::{IssueRef, KnownIssueState};
    use crate::protocol::Response;
    use crate::protocol::samples::issue::sample_issue;
    use crate::protocol::samples::sample_recorded;
    use crate::queue::Priority;
    use crate::task::TaskId;

    fn issue(repository: Option<&str>, number: u64) -> IssueRef {
        IssueRef {
            repository: repository.map(str::to_owned),
            number,
        }
    }

    /// One in each status.
    pub(crate) fn sample_blockers() -> Vec<Blocker> {
        let task = TaskId::new(5).unwrap();
        let base_commit = Some("c0ffee".to_owned());
        let why = "GitHub does not show it".to_owned();
        let other = Some("yournook/other");
        [
            (issue(None, 3), BlockerStatus::Task { task }),
            (issue(None, 4), BlockerStatus::Open),
            (issue(None, 5), BlockerStatus::Completed { base_commit }),
            (issue(other, 6), BlockerStatus::NotPlanned),
            (issue(other, 7), BlockerStatus::Unreadable { why }),
        ]
        .map(|(issue, status)| Blocker { issue, status })
        .to_vec()
    }

    pub(crate) fn sample_change() -> IssueChange {
        IssueChange {
            state: KnownIssueState::Closed,
            lost_label: true,
            has_new_text: true,
            new_blockers: vec![issue(None, 8), issue(Some("yournook/other"), 9)],
            lost_blockers: vec![issue(None, 4)],
            needs_agreement: true,
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        vec![
            sample_recorded(31, Event::IssueChanged(sample_change())),
            sample_recorded(32, Event::IssueUpdated(sample_issue())),
            sample_recorded(
                40,
                Event::BlockersChanged(BlockersChanged {
                    blocked_by: sample_blockers(),
                }),
            ),
            sample_recorded(
                41,
                Event::PriorityChanged(PriorityChanged {
                    priority: Priority::Low,
                }),
            ),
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
                   its title or text changed, and the task goes on with the old one; \
                   it is blocked by #8, yournook/other#9 now, and the task does not wait for \
                   that; it is not blocked by #4 any more";
        assert_eq!(sample_change().describe().as_deref(), Some(all));
        for (state, says) in [
            (KnownIssueState::Gone, "it was deleted or moved"),
            (KnownIssueState::NotPlanned, "it was closed as not planned"),
        ] {
            let change = IssueChange {
                state,
                ..IssueChange::default()
            };
            assert_eq!(change.describe().as_deref(), Some(says));
        }
    }
}
