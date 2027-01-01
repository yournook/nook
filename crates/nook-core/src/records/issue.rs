//! Anyone can write an issue in a public repository, so nothing in it is trusted. A person reads
//! the text and starts the task. Only an issue of a member of the repository becomes a task by its
//! label alone, and that of anybody else once a person has agreed to its text, see [`agreement`].
//! That text is recorded with the task.
//!
//! What a client does with an issue is here, so that every client makes the same task of it.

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

/// GitHub gives at most so many entries at once.
const PAGE: usize = 100;

/// A repository with more issues has only its newest ones listed.
const PAGES: usize = 10;

#[derive(Debug, Deserialize)]
struct Entry {
    number: u64,
    html_url: String,
    title: String,
    #[serde(deserialize_with = "nullable")]
    body: Option<String>,
    labels: Vec<Label>,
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

/// A missing field is `None`, and `null` is refused, which `Option` would read as missing.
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
        // GitHub does not say how many there are.
        others.extend((2..=PAGES).map(|number| spawn_blocking(page(number))));
    }
    let mut others = others.into_iter();
    let mut issues = Vec::new();
    // An issue that is opened meanwhile moves the last one of a page to the next.
    let mut seen = HashSet::new();
    let has_more = loop {
        let is_full = entries.len() == PAGE;
        issues.extend(
            entries
                .into_iter()
                .filter(|entry| entry.pull_request.is_none() && seen.insert(entry.number))
                .map(OpenIssue::from),
        );
        // An error after the last page means nothing.
        let next = others.next().filter(|_| is_full);
        let Some(next) = next else {
            break is_full;
        };
        let next = Handle::current().block_on(next);
        entries = next.unwrap_or_else(|error| resume_unwind(error.into_panic()))?;
    };
    Ok(OpenIssues { issues, has_more })
}

/// The issue can be open or closed.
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
    // GitHub answers for a moved issue with the one in the other repository.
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
