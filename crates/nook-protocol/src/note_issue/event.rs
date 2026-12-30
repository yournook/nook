//! What is recorded about an issue from a note.

use serde::{Deserialize, Serialize};

/// The data of [`Event::IssueOpened`](crate::event::Event::IssueOpened). The user opened an issue
/// on GitHub from the note of a run, after they had seen it.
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

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{IssueOpened, NoteIssue};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    #[must_use]
    pub fn sample_issue_opened() -> IssueOpened {
        IssueOpened {
            run: 1,
            issue: NoteIssue {
                number: 61,
                url: "https://github.com/yournook/app/issues/61".to_owned(),
            },
        }
    }

    #[must_use]
    pub fn all() -> Vec<Response> {
        vec![sample_recorded(
            30,
            Event::IssueOpened(sample_issue_opened()),
        )]
    }
}
