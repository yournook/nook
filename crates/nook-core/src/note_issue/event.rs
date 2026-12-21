//! What is recorded about an issue from a note.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
#[cfg(doc)]
use crate::store::StoreError;
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::TaskId;

/// The data of [`Event::IssueOpened`]. The user opened an issue on GitHub from the note of a
/// run, after they had seen it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueOpened {
    /// The run whose note the issue is from.
    pub run: u32,
    /// The issue.
    #[serde(flatten)]
    pub issue: NoteIssue,
}

/// An issue that was opened from a note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteIssue {
    /// Its number in the repository.
    pub number: u64,
    /// Its page.
    pub url: String,
}

impl EventStore {
    /// Records the issue that the user opened from a note.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub(crate) fn record_issue(&mut self, id: TaskId, opened: IssueOpened) -> Result<(), Error> {
        self.record(id, &Event::IssueOpened(opened))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{IssueOpened, NoteIssue};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn sample_issue_opened() -> IssueOpened {
        IssueOpened {
            run: 1,
            issue: NoteIssue {
                number: 61,
                url: "https://github.com/yournook/app/issues/61".to_owned(),
            },
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        vec![sample_recorded(
            30,
            Event::IssueOpened(sample_issue_opened()),
        )]
    }
}
