//! The issues of a repository on GitHub, which a task can be started from.
//!
//! Anyone can write an issue in a public repository, so nothing in it is trusted. A person
//! reads the text, in Nook or on GitHub, and starts the task. Only an issue of a member of
//! the repository becomes a task by its label alone, and that of anybody else once a person
//! has agreed to its text, see [`agreement`]. The text that the task began with is recorded
//! with it, whatever happens to the issue afterwards.
//!
//! What a client does with an issue is here, so that every client makes the same task of
//! it: [`Issue::cleaned`] when it arrives, [`Issue::text`] or [`Issue::text_with`] for the
//! prompt, and [`BranchName::for_issue`](crate::branch::BranchName::for_issue), which the
//! daemon uses if the client names no branch.
//!
//! The issues with the label of `[github.issues]` are read all the time, and kept in the
//! database with what blocks each of them. That is [`known`]. The scheduler makes tasks of
//! them, see `scheduler/follow/label.rs`.

pub mod agreement;
pub(crate) mod answer;
pub(crate) mod counted;
mod depends_on;
pub(crate) mod event;
pub mod known;
pub mod plan;
pub(crate) mod report;

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::Error;
use crate::environment::Environment;
use crate::github::{GitHub, nullable, repository_of};
use crate::text::{plain, plain_line};

/// How many entries GitHub gives at once, which is the most it allows.
const PAGE: usize = 100;

/// How many pages are read. A repository with more issues than that has only its newest
/// ones listed.
const PAGES: usize = 10;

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
    pub(crate) fn has_text_of(&self, other: &Self) -> bool {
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

/// An issue as GitHub gives it, alone or in a list.
#[derive(Debug, Deserialize)]
struct Entry {
    number: u64,
    html_url: String,
    title: String,
    #[serde(deserialize_with = "nullable")]
    body: Option<String>,
    labels: Vec<Label>,
    /// `open` or `closed`.
    state: String,
    /// Only a pull request has this. To GitHub, they are issues too.
    #[serde(default, deserialize_with = "only_if_there")]
    pull_request: Option<Map<String, Value>>,
}

impl From<Entry> for OpenIssue {
    fn from(entry: Entry) -> Self {
        Self {
            issue: Issue {
                number: entry.number,
                url: entry.html_url,
                title: entry.title,
                body: entry.body.unwrap_or_default(),
            },
            labels: entry.labels.into_iter().map(|label| label.name).collect(),
        }
    }
}

/// A field that only some answers have. One that is missing is `None`, and `null` is
/// refused, which `Option` would read as missing.
fn only_if_there<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
struct Label {
    name: String,
}

/// Asks GitHub for the open issues of the repository that `repo` pushes to.
pub(crate) fn open_issues(repo: &Path, environment: &Environment) -> Result<OpenIssues, Error> {
    let repository = repository_of(repo)?;
    let github = GitHub {
        environment,
        repository: &repository,
    };
    let mut issues = Vec::new();
    // An issue that is opened meanwhile moves the last one of a page to the next page.
    let mut seen = HashSet::new();
    let mut has_more = true;
    for page in 1..=PAGES {
        let path = format!("issues?state=open&per_page={PAGE}&page={page}");
        let entries: Vec<Entry> = github.get(&path)?;
        has_more = entries.len() == PAGE;
        issues.extend(
            entries
                .into_iter()
                .filter(|entry| entry.pull_request.is_none() && seen.insert(entry.number))
                .map(OpenIssue::from),
        );
        if !has_more {
            break;
        }
    }
    Ok(OpenIssues { issues, has_more })
}

/// Asks GitHub for the issue `number` of the repository that `repo` pushes to, whether it
/// is open or closed.
pub(crate) fn named_issue(
    repo: &Path,
    environment: &Environment,
    number: u64,
) -> Result<NamedIssue, Error> {
    let repository = repository_of(repo)?;
    let github = GitHub {
        environment,
        repository: &repository,
    };
    let entry: Entry = match github.get(&format!("issues/{number}")) {
        // GitHub says the same for an issue that is missing.
        Err(Error::NoAccessToRepository { repository }) => {
            return Err(Error::other(format!(
                "GitHub has no issue #{number} in {repository} that your login can see; `gh auth \
                 status` shows the login"
            )));
        }
        found => found?,
    };
    if entry.pull_request.is_some() {
        return Err(Error::other(format!(
            "#{number} is a pull request and not an issue"
        )));
    }
    // GitHub answers for an issue that was moved with the one in the other repository.
    if entry.number != number {
        let url = entry.html_url;
        return Err(Error::other(format!("issue #{number} was moved to {url}")));
    }
    Ok(NamedIssue {
        is_closed: entry.state == "closed",
        issue: OpenIssue::from(entry).issue,
    })
}

#[cfg(test)]
mod tests;
