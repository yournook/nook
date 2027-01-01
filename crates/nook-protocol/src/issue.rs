//! Issues on GitHub. Anyone can write one in a public repository, so nothing in it is trusted.

use serde::{Deserialize, Serialize};

use crate::text::{plain, plain_line};

pub mod agreement;
pub mod depends_on;
pub mod event;
pub mod known;

/// With its text as it was when it was read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub number: u64,
    pub url: String,
    pub title: String,
    /// This is empty if nobody wrote one.
    pub body: String,
}

impl Issue {
    /// A title that begins with ASCII punctuation, such as `--help` or `/clear`, could be an option
    /// or a command for the agent, so it does not come first.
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

    #[must_use]
    pub fn text_with(&self, added: Option<&str>) -> String {
        let text = self.text();
        match added {
            Some(added) => format!("{text}\n\n{added}"),
            None => text,
        }
    }

    #[must_use]
    pub fn has_text_of(&self, other: &Self) -> bool {
        (&self.title, &self.body) == (&other.title, &other.body)
    }

    /// Without what could control a terminal, and with the title on one line.
    #[must_use]
    pub fn cleaned(self) -> Self {
        Self {
            title: plain_line(&self.title),
            body: plain(&self.body),
            ..self
        }
    }
}

/// The answer to [`Request::ReadIssue`](crate::protocol::Request::ReadIssue).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedIssue {
    #[serde(flatten)]
    pub issue: Issue,
    pub is_closed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenIssue {
    #[serde(flatten)]
    pub issue: Issue,
    pub labels: Vec<String>,
}

/// The answer to [`Request::ListIssues`](crate::protocol::Request::ListIssues).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenIssues {
    /// The newest first.
    pub issues: Vec<OpenIssue>,
    pub has_more: bool,
}

#[cfg(test)]
mod tests;
