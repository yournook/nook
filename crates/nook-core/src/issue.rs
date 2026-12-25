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
mod tests {
    use nook_test_support::{FakeGitHub, TempHome, TestRepo};
    use tokio::runtime::Builder;
    use tokio::task::spawn_blocking;

    use super::{Issue, NamedIssue, named_issue};
    use crate::environment::Environment;
    use crate::store::fixture::{Fixture, created};

    fn issue(title: &str, body: &str) -> Issue {
        Issue {
            number: 52,
            url: "https://github.com/yournook/app/issues/52".to_owned(),
            title: title.to_owned(),
            body: body.to_owned(),
        }
    }

    fn text(title: &str, body: &str) -> String {
        issue(title, body).text()
    }

    #[test]
    fn what_the_user_adds_is_a_paragraph_after_the_text() {
        let issue = issue("Fix it", "Now.\n");
        assert_eq!(issue.text_with(None), "Fix it\n\nNow.");
        let added = issue.text_with(Some("Keep it short."));
        assert_eq!(added, "Fix it\n\nNow.\n\nKeep it short.");
    }

    #[test]
    fn a_cleaned_issue_cannot_control_a_terminal_and_has_a_title_of_one_line() {
        let raw = issue("Fix\n\u{1b}[31mit\tnow", "a\r\n\u{1b}]0;title\u{7}\tb\u{0}");
        assert_eq!(raw.cleaned(), issue("Fix it now", "a\n\tb"));
    }

    /// What nook finds under `number`, or why it finds nothing.
    fn named(
        number: u64,
        path: Option<&str>,
        set_up: impl FnOnce(&FakeGitHub),
    ) -> Result<NamedIssue, String> {
        let home = TempHome::new();
        let github = FakeGitHub::new(home.path());
        set_up(&github);
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["remote", "add", "origin", FakeGitHub::URL]);
        let fakes = home.path().join("github/bin");
        let with_gh = format!("{}:{}", fakes.display(), std::env::var("PATH").unwrap());
        let path = path.map_or(with_gh, str::to_owned);
        // Without a HOME, a real `gh` would write its files into this repository.
        let own_home = home.path().display().to_string();
        let environment = Environment::from_iter([("PATH", path), ("HOME", own_home)]);
        let repo = repo.path().to_owned();
        let work = move || named_issue(&repo, &environment, number);
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let found = runtime.block_on(async { spawn_blocking(work).await });
        found.unwrap().map_err(|error| error.to_string())
    }

    #[test]
    fn an_issue_is_found_by_its_number_whether_it_is_open_or_closed() {
        for is_closed in [false, true] {
            let found = named(52, None, |github| {
                github.set_issues(&[(61, "Other", "", &[]), (52, "Fix it", "Now.", &["bug"])]);
                if is_closed {
                    github.close_issue(52);
                }
            });
            let issue = issue("Fix it", "Now.");
            assert_eq!(found, Ok(NamedIssue { issue, is_closed }));
        }
    }

    #[test]
    fn what_is_no_issue_of_the_repository_is_named() {
        let one = |github: &FakeGitHub| github.set_issues(&[(52, "Fix it", "", &[])]);
        for (number, says) in [
            (
                53,
                "GitHub has no issue #53 in yournook/app that your login can see; \
                 `gh auth status` shows the login",
            ),
            (9999, "#9999 is a pull request and not an issue"),
        ] {
            assert_eq!(named(number, None, one), Err(says.to_owned()));
        }
        let moved = named(52, None, |github| {
            one(github);
            github.move_issue(52, "https://github.com/yournook/other/issues/7", 7);
        });
        let says = "issue #52 was moved to https://github.com/yournook/other/issues/7";
        assert_eq!(moved, Err(says.to_owned()));
    }

    #[test]
    fn a_missing_gh_and_a_missing_login_are_named() {
        let says = "the GitHub CLI `gh` was not found; install it from https://cli.github.com \
                    and run `gh auth login`";
        let found = named(52, Some("/nonexistent"), |_| {});
        assert_eq!(found, Err(says.to_owned()));
        let says = "you are not logged in to GitHub; run `gh auth login`";
        let found = named(52, None, |github| github.log_out(true));
        assert_eq!(found, Err(says.to_owned()));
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

    #[test]
    fn the_issue_of_a_task_is_kept() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let issue = issue("Fix \"it\"", "Now.\n\nAll.");
        let from_issue = created("nook/1").with_issue(Some(issue.clone()));
        let id = store.create_task(|_| from_issue).unwrap().id;
        store.create_task(|_| created("nook/2")).unwrap();

        let tasks = store.tasks().unwrap();
        assert_eq!(tasks[0].id, id);
        assert_eq!(tasks[0].issue, Some(issue));
        assert_eq!(tasks[1].issue, None);
        assert_eq!(fixture.open().tasks().unwrap(), tasks);
    }
}
