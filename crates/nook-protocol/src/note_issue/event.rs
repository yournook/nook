//! What is recorded about an issue from a note.

use serde::{Deserialize, Serialize};

/// The data of [`Event::IssueOpened`](crate::event::Event::IssueOpened). The user opened an issue
/// on GitHub from the note of a run, after they had seen it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueOpened {
    pub run: u32,
    #[serde(flatten)]
    pub issue: NoteIssue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteIssue {
    pub number: u64,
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
