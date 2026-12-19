//! The issues of a repository on GitHub, which a task can be started from.
//!
//! Anyone can write an issue in a public repository, so nothing in it is trusted. Nook
//! only lists it. The user reads the text and starts the task, and what they read is
//! recorded with the task, whatever happens to the issue afterwards.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::environment::Environment;
use crate::pull_request::{GitHub, repository_of};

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

/// The open issues of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenIssues {
    /// The issues, the newest first.
    pub issues: Vec<OpenIssue>,
    /// Whether there are older ones that are not in the list.
    pub has_more: bool,
}

/// An entry of the list that GitHub gives.
#[derive(Debug, Deserialize)]
struct Entry {
    number: u64,
    html_url: String,
    title: String,
    body: Option<String>,
    labels: Vec<Label>,
    /// Only a pull request has this. GitHub lists them as issues too.
    pull_request: Option<serde::de::IgnoredAny>,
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
        let entries: Vec<Entry> = github.api(&path, None)?;
        has_more = entries.len() == PAGE;
        issues.extend(
            entries
                .into_iter()
                .filter(|entry| entry.pull_request.is_none() && seen.insert(entry.number))
                .map(|entry| OpenIssue {
                    issue: Issue {
                        number: entry.number,
                        url: entry.html_url,
                        title: entry.title,
                        body: entry.body.unwrap_or_default(),
                    },
                    labels: entry.labels.into_iter().map(|label| label.name).collect(),
                }),
        );
        if !has_more {
            break;
        }
    }
    Ok(OpenIssues { issues, has_more })
}

#[cfg(test)]
mod tests {
    use super::Issue;

    fn text(title: &str, body: &str) -> String {
        let issue = Issue {
            number: 52,
            url: "https://github.com/yournook/app/issues/52".to_owned(),
            title: title.to_owned(),
            body: body.to_owned(),
        };
        issue.text()
    }

    #[test]
    fn the_text_is_the_title_and_the_body_if_there_is_one() {
        assert_eq!(text("Fix it", "Now.\n\nAll.\n"), "Fix it\n\nNow.\n\nAll.");
        assert_eq!(text("ログインを直す", " \n"), "ログインを直す");
    }

    #[test]
    fn a_title_like_an_option_or_a_command_does_not_come_first() {
        assert_eq!(text("--help", ""), "Issue #52: --help");
        assert_eq!(text(" /clear", "now"), "Issue #52: /clear\n\nnow");
    }
}
