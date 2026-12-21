//! What is recorded about an issue from a note.

use serde::{Deserialize, Serialize};

#[cfg(doc)]
use crate::event::Event;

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
