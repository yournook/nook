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
//! prompt, and [`BranchName::for_issue`](crate::repository::branch::BranchName::for_issue), which
//! the daemon uses if the client names no branch.
//!
//! The issues with the label of `[github.issues]` are read all the time, and kept in the
//! database with what blocks each of them. That is [`known`]. The scheduler makes tasks of
//! them, see `service/scheduler/follow/label.rs`.

use std::collections::HashSet;
use std::panic::resume_unwind;
use std::path::Path;

use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use tokio::runtime::Handle;
use tokio::task::spawn_blocking;

use crate::Error;
use crate::repository::github::{GitHub, nullable, repository_of};
use crate::system::environment::Environment;

pub use nook_protocol::issue::*;

pub mod agreement;
pub(crate) mod answer;
pub mod depends_on;
pub mod event;
pub mod known;
pub(crate) mod report;

/// How many entries GitHub gives at once, which is the most it allows.
const PAGE: usize = 100;

/// How many pages are read. A repository with more issues than that has only its newest
/// ones listed.
const PAGES: usize = 10;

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
    let page = |page: usize| {
        let (environment, repository) = (environment.clone(), repository.clone());
        move || -> Result<Vec<Entry>, Error> {
            let github = GitHub {
                environment: &environment,
                repository: &repository,
            };
            github.get(&format!("issues?state=open&per_page={PAGE}&page={page}"))
        }
    };
    let mut entries = page(1)()?;
    let mut others = Vec::new();
    if entries.len() == PAGE {
        // All at once, because GitHub does not say how many there are.
        others.extend((2..=PAGES).map(|number| spawn_blocking(page(number))));
    }
    let mut others = others.into_iter();
    let mut issues = Vec::new();
    // An issue that is opened meanwhile moves the last one of a page to the next page.
    let mut seen = HashSet::new();
    let has_more = loop {
        let is_full = entries.len() == PAGE;
        issues.extend(
            entries
                .into_iter()
                .filter(|entry| entry.pull_request.is_none() && seen.insert(entry.number))
                .map(OpenIssue::from),
        );
        // What comes after the last page is not waited for, and an error there means nothing.
        let next = others.next().filter(|_| is_full);
        let Some(next) = next else {
            break is_full;
        };
        let next = Handle::current().block_on(next);
        entries = next.unwrap_or_else(|error| resume_unwind(error.into_panic()))?;
    };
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
