//! The issues of a repository on GitHub, which a task can be started from.
//!
//! Anyone can write an issue in a public repository, so nothing in it is trusted.

use serde::{Deserialize, Serialize};

use crate::text::{plain, plain_line};

pub mod agreement;
pub mod depends_on;
pub mod event;
pub mod known;

/// An issue on GitHub, with its text as it was when it was read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    /// Its number in the repository.
    pub number: u64,
    /// Its page.
    pub url: String,
    /// Its title.
    pub title: String,
    /// Its text, which is empty if nobody wrote one.
    pub body: String,
}

impl Issue {
    /// The title and the text, as an agent gets them.
    ///
    /// A title that begins with ASCII punctuation, such as `--help` or `/clear`, could be
    /// an option or a command for the agent, so it does not come first.
    #[must_use]
    pub fn text(&self) -> String {
        let (title, body) = (self.title.trim(), self.body.trim_end());
        let mut text = String::new();
        if title.starts_with(|first: char| first.is_ascii_punctuation()) {
            text = format!("Issue #{}: ", self.number);
        }
        text += title;
        if !body.is_empty() {
            text += "\n\n";
            text += body;
        }
        text
    }

    /// [`Issue::text`], and after it what the user `added`, in a paragraph of its own.
    #[must_use]
    pub fn text_with(&self, added: Option<&str>) -> String {
        let text = self.text();
        match added {
            Some(added) => format!("{text}\n\n{added}"),
            None => text,
        }
    }

    /// Whether an agent gets the same from both.
    #[must_use]
    pub fn has_text_of(&self, other: &Self) -> bool {
        (&self.title, &self.body) == (&other.title, &other.body)
    }

    /// This issue without what could control a terminal, and with its title on one line.
    #[must_use]
    pub fn cleaned(self) -> Self {
        Self {
            title: plain_line(&self.title),
            body: plain(&self.body),
            ..self
        }
    }
}

/// An issue that the user named by its number. The answer to
/// [`Request::ReadIssue`](crate::protocol::Request::ReadIssue).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedIssue {
    /// The issue.
    #[serde(flatten)]
    pub issue: Issue,
    /// Whether it is closed.
    pub is_closed: bool,
}

/// An issue in the list of the open ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenIssue {
    /// The issue.
    #[serde(flatten)]
    pub issue: Issue,
    /// The names of its labels.
    pub labels: Vec<String>,
}

/// The open issues of a repository. The answer to
/// [`Request::ListIssues`](crate::protocol::Request::ListIssues).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenIssues {
    /// The issues, the newest first.
    pub issues: Vec<OpenIssue>,
    /// Whether there are older ones that are not in the list.
    pub has_more: bool,
}

#[cfg(test)]
mod tests;
