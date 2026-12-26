//! An issue on GitHub that the user opens from the note of an agent.
//!
//! The agent wrote the note, and the repository can be public. So Nook only drafts the
//! issue. The user sees the repository, the title, and the whole text, can change both,
//! and confirms. Exactly that is sent, and only then. One note gets one issue, whose
//! number is recorded with the task.

pub(crate) mod event;

use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::Error;
use crate::environment::Environment;
use crate::event::{IssueOpened, NoteIssue};
use crate::github::{GitHub, repository_of};
use crate::pull_request::repository_with;
use crate::status::{AgentReport, TaskDetails};
use crate::store::EventStore;
use crate::task::{TaskId, TaskState};

/// Held while an issue is opened, so that a note never gets two.
pub(crate) static OPENING: Mutex<()> = Mutex::new(());

/// An issue as Nook drafts it from a note, or as the user confirmed it. The answer to
/// [`Request::DraftIssue`](crate::protocol::Request::DraftIssue).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueDraft {
    /// The run whose note it is from.
    pub run: u32,
    /// The repository on GitHub, as `owner/name`.
    pub repository: String,
    /// The title.
    pub title: String,
    /// The text.
    pub body: String,
}

/// The issue that GitHub opened, as it tells it.
#[derive(Debug, Deserialize)]
struct Opened {
    number: u64,
    html_url: String,
}

/// Drafts an issue from the note of `run` of the task of `details`, or from its last note
/// without an issue. The repository is the one that `repo` pushes to. Asks nobody.
pub(crate) fn draft(
    repo: &Path,
    details: &TaskDetails,
    run: Option<u32>,
) -> Result<IssueDraft, Error> {
    let report = note_of(details, run)?;
    let note = report
        .note
        .as_ref()
        .ok_or_else(|| no_note(details.task.id, run))?;
    let repository = repository_of(repo)?;
    let (id, branch) = (details.task.id, &details.task.branch);
    let pull_request = details.pull_request.as_ref();
    let here = pull_request.filter(|open| repository_with(open) == Some(repository.clone()));
    let pull_request = here.map_or_else(String::new, |open| {
        format!(" Its pull request is #{}.", open.number)
    });
    let from = format!(
        "From a note that the agent of Nook task {id} left in run {}, on the branch \
         `{branch}`.{pull_request}",
        report.run
    );
    let cut = if note.is_cut {
        "\n\nThe note is cut here. The agent wrote more."
    } else {
        ""
    };
    Ok(IssueDraft {
        run: report.run,
        repository,
        title: note.first_line(),
        body: format!("{}{cut}\n\n---\n{from}\n", note.text),
    })
}

/// Opens the issue that the user confirmed, and records it with the task `id`, whose
/// details are `details`.
pub(crate) fn open(
    store: &mut EventStore,
    repo: &Path,
    environment: &Environment,
    details: &TaskDetails,
    confirmed: &IssueDraft,
) -> Result<IssueOpened, Error> {
    let id = details.task.id;
    note_of(details, Some(confirmed.run))?;
    let title = confirmed.title.trim();
    if title.is_empty() {
        return Err(Error::other("an issue needs a title"));
    }
    let repository = repository_of(repo)?;
    if repository != confirmed.repository {
        return Err(Error::other(format!(
            "the issue would go to {repository}, not to {} as shown, so nothing was sent; look at \
             it again",
            confirmed.repository
        )));
    }
    let github = GitHub {
        environment,
        repository: &repository,
    };
    let request = json!({ "title": title, "body": confirmed.body });
    let opened: Opened = github
        .send("POST", "issues", &request)
        .map_err(|source| Error::failed(format!("no issue was opened in {repository}"), source))?;
    let opened = IssueOpened {
        run: confirmed.run,
        issue: NoteIssue {
            number: opened.number,
            url: opened.html_url,
        },
    };
    store.record_issue(id, opened.clone())?;
    tracing::info!(task = %id, url = opened.issue.url, "opened an issue from a note");
    Ok(opened)
}

fn no_note(id: TaskId, run: Option<u32>) -> Error {
    let run = run.map_or_default(|run| format!(" in run {run}"));
    Error::other(format!("the agent of task {id} left no note{run}"))
}

/// The run with the note of `run`, or the last one with a note that has no issue yet. A
/// note with an issue gets no second one, and one that the agent can still replace gets none yet.
fn note_of(details: &TaskDetails, run: Option<u32>) -> Result<&AgentReport, Error> {
    let id = details.task.id;
    let mut with_note = details
        .agent_runs
        .iter()
        .filter(|report| report.note.is_some());
    let report = if let Some(run) = run {
        with_note.find(|report| report.run == run)
    } else {
        let all: Vec<&AgentReport> = with_note.collect();
        let without = all.iter().rfind(|report| report.issue.is_none());
        without.or(all.last()).copied()
    };
    let report = report.ok_or_else(|| no_note(id, run))?;
    if let Some(issue) = &report.issue {
        return Err(Error::other(format!(
            "issue #{} was opened from this note of task {id} already",
            issue.number
        )));
    }
    // It was sent back after this note, and its next one would seem to have the issue.
    let is_last = { details.agent_runs.last() }.is_some_and(|last| last.run == report.run);
    if details.task.state == TaskState::Running && is_last {
        return Err(Error::other(format!(
            "the agent of task {id} still works and can replace this note; open the issue once it \
             has ended"
        )));
    }
    Ok(report)
}

/// The words of `text` with a path in the folder `home`, which tells others the name of
/// the user and how their machine is set up. Each comes once, in the order of `text`.
#[must_use]
pub fn home_paths(text: &str, home: &Path) -> Vec<String> {
    let Some(home) = home.to_str().map(|home| home.trim_end_matches('/')) else {
        return Vec::new();
    };
    // The root, or a home of one letter, would be in every path.
    if home.len() < 2 {
        return Vec::new();
    }
    let quotes = |char: char| "\"'`()[]<>,;".contains(char);
    let mut found: Vec<String> = Vec::new();
    for word in text.split(|char: char| char.is_whitespace() || quotes(char)) {
        let Some(at) = word.find(home) else {
            continue;
        };
        let rest = &word[at + home.len()..];
        if (rest.is_empty() || rest.starts_with('/')) && !found.iter().any(|known| known == word) {
            found.push(word.to_owned());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use nook_test_support::{
        FakeGitHub, FixedGh, TempHome, TestRepo, assert_malformed_answers_refused,
    };
    use serde_json::json;
    use tokio::runtime::{Builder, Runtime};
    use tokio::task::spawn_blocking;

    use super::{IssueDraft, draft, home_paths, open};
    use crate::Error;
    use crate::environment::Environment;
    use crate::error::describe;
    use crate::event::{AgentNote, IssueOpened, NoteIssue, PullRequest, StateChanged, TaskCreated};
    use crate::paths::NookDir;
    use crate::status::{self, AgentReport, TaskDetails};
    use crate::store::EventStore;
    use crate::task::{TaskId, TaskState};
    use crate::transition::Trigger;

    const BODY: &str = "The retry can hang\nin the mailer.\n\n---\nFrom a note that the agent \
                        of Nook task 1 left in run 1, on the branch `nook/1`.\n";

    /// A task whose agent left a note, in a repository on a GitHub that is a directory.
    struct Fixture {
        home: TempHome,
        repo: TestRepo,
        github: FakeGitHub,
        store: EventStore,
        id: TaskId,
        environment: Environment,
        runtime: Runtime,
    }

    impl Fixture {
        fn new() -> Self {
            let home = TempHome::new();
            let github = FakeGitHub::new(home.path());
            let repo = TestRepo::init(home.path().join("repo"));
            repo.git(&["remote", "add", "origin", FakeGitHub::URL]);
            let nook = NookDir::new(home.nook_dir());
            let mut store = EventStore::open(&nook, &"app".parse().unwrap()).unwrap();
            let id = store
                .create_task(|_| TaskCreated {
                    branch: "nook/1".to_owned(),
                    worktree: PathBuf::from("/n/worktrees/app/nook-1"),
                    state: TaskState::Preparing,
                    reason: "started".to_owned(),
                    prompt: Some("Send the mail".to_owned()),
                    agent: Some("fake".to_owned()),
                    scope: Vec::new(),
                    interactive: false,
                    issue: None,
                    title: None,
                    by_label: false,
                    after: Vec::new(),
                    blocked_by: Vec::new(),
                    priority: crate::queue::Priority::Normal,
                    from_file: None,
                    reach: None,
                })
                .unwrap()
                .id;
            let note = AgentNote {
                text: "The retry can hang\nin the mailer.".to_owned(),
                is_cut: false,
                is_complete: true,
                before_sent_back: false,
            };
            store.record_note(id, note).unwrap();
            let fakes = home.path().join("github/bin");
            let path = format!("{}:{}", fakes.display(), std::env::var("PATH").unwrap());
            // Without a HOME, a real `gh` would write its files into this repository.
            let own_home = home.path().display().to_string();
            Self {
                environment: Environment::from_iter([("PATH", path), ("HOME", own_home)]),
                runtime: Builder::new_current_thread().enable_all().build().unwrap(),
                home,
                repo,
                github,
                store,
                id,
            }
        }

        fn go_on(&mut self, from: TaskState, trigger: Trigger) {
            let change = StateChanged::new(from, trigger, "test".to_owned()).unwrap();
            self.store.change_state(self.id, change).unwrap();
        }

        fn details(&self) -> TaskDetails {
            let logs = self.home.path().join("logs");
            status::details(&self.store, &logs, self.id).unwrap()
        }

        fn draft(&self) -> Result<IssueDraft, Error> {
            draft(self.repo.path(), &self.details(), None)
        }

        /// Opens the issue as the daemon does, on a thread that may wait for `gh`.
        fn open(&self, confirmed: &IssueDraft) -> Result<IssueOpened, Error> {
            let details = self.details();
            let nook = NookDir::new(self.home.nook_dir());
            let (repo, environment) = (self.repo.path().to_owned(), self.environment.clone());
            let confirmed = confirmed.clone();
            let work = move || {
                let mut store = EventStore::open(&nook, &"app".parse().unwrap()).unwrap();
                open(&mut store, &repo, &environment, &details, &confirmed)
            };
            self.runtime
                .block_on(async { spawn_blocking(work).await })
                .unwrap()
        }

        /// The issue of the note, as the details tell it.
        fn issue(&self) -> Option<NoteIssue> {
            self.details().agent_runs[0].issue.clone()
        }
    }

    fn opened(number: u64) -> IssueOpened {
        IssueOpened {
            run: 1,
            issue: NoteIssue {
                number,
                url: format!("https://github.com/yournook/app/issues/{number}"),
            },
        }
    }

    #[test]
    fn github_gets_the_issue_as_the_user_confirmed_it_and_once() {
        let fixture = Fixture::new();
        let drafted = fixture.draft().unwrap();
        assert_eq!(
            drafted,
            IssueDraft {
                run: 1,
                repository: "yournook/app".to_owned(),
                title: "The retry can hang".to_owned(),
                body: BODY.to_owned(),
            }
        );

        let confirmed = IssueDraft {
            title: "  Mailer retry hangs ".to_owned(),
            body: format!("{BODY}\nSeen twice.\n"),
            ..drafted
        };
        assert_eq!(fixture.open(&confirmed).unwrap(), opened(61));
        let sent = json!({ "title": "Mailer retry hangs", "body": confirmed.body });
        assert_eq!(fixture.github.opened_issues(), [sent]);
        assert_eq!(fixture.issue(), Some(opened(61).issue));

        let twice = "issue #61 was opened from this note of task 1 already";
        assert_eq!(fixture.draft().unwrap_err().to_string(), twice);
        assert_eq!(fixture.open(&confirmed).unwrap_err().to_string(), twice);
        assert_eq!(fixture.github.opened_issues().len(), 1);
    }

    /// An agent that was sent back can leave another note in the same run.
    #[test]
    fn a_note_that_the_agent_can_still_replace_gets_no_issue_yet() {
        let mut fixture = Fixture::new();
        let drafted = fixture.draft().unwrap();
        fixture.go_on(TaskState::Preparing, Trigger::PreparationSucceeded);
        let still = "the agent of task 1 still works and can replace this note; open the issue \
                     once it has ended";
        assert_eq!(fixture.draft().unwrap_err().to_string(), still);
        assert_eq!(fixture.open(&drafted).unwrap_err().to_string(), still);
        assert_eq!(fixture.github.opened_issues().len(), 0);

        // The note of an earlier run stays.
        let mut details = fixture.details();
        details.agent_runs.push(AgentReport {
            run: 2,
            note: None,
            ..details.agent_runs[0].clone()
        });
        assert_eq!(draft(fixture.repo.path(), &details, None).unwrap(), drafted);

        fixture.go_on(TaskState::Running, Trigger::AgentSucceeded);
        assert_eq!(fixture.open(&drafted).unwrap(), opened(61));
    }

    #[test]
    fn an_answer_of_github_that_cannot_be_read_records_no_issue() {
        let valid =
            json!({ "number": 61, "html_url": "https://github.com/yournook/app/issues/61" });
        assert_malformed_answers_refused(&valid, &[], |bytes| {
            // Each try needs a note without an issue.
            let mut fixture = Fixture::new();
            let gh = FixedGh::new(fixture.home.path());
            fixture.environment = Environment::from_iter([("PATH", gh.path())]);
            gh.print(bytes);
            let drafted = fixture.draft().unwrap();
            let opened = fixture.open(&drafted).is_ok();
            assert_eq!(fixture.issue().is_some(), opened);
            opened
        });
    }

    #[test]
    fn what_stands_in_the_way_is_said_and_nothing_is_recorded() {
        let mut fixture = Fixture::new();
        let drafted = fixture.draft().unwrap();
        let failure = |fixture: &Fixture| describe(&fixture.open(&drafted).unwrap_err());
        let not_opened = "no issue was opened in yournook/app: ";

        fixture.github.log_out(true);
        let logged_out = "you are not logged in to GitHub; run `gh auth login`";
        assert_eq!(failure(&mut fixture), format!("{not_opened}{logged_out}"));
        fixture.github.log_out(false);

        fixture.github.refuse_issues(true);
        let disabled = "GitHub did not answer as expected: Issues are disabled for this repo \
                        (HTTP 410)";
        assert_eq!(failure(&mut fixture), format!("{not_opened}{disabled}"));
        fixture.github.refuse_issues(false);

        let with_gh = fixture.environment.clone();
        fixture.environment = Environment::from_iter([("PATH", "/nonexistent")]);
        let missing = "the GitHub CLI `gh` was not found; install it from https://cli.github.com \
                       and run `gh auth login`";
        assert_eq!(failure(&mut fixture), format!("{not_opened}{missing}"));
        fixture.environment = with_gh;
        assert_eq!(fixture.issue(), None);

        let blank = IssueDraft {
            title: " \t".to_owned(),
            ..drafted.clone()
        };
        assert_eq!(
            fixture.open(&blank).unwrap_err().to_string(),
            "an issue needs a title"
        );
        let elsewhere = IssueDraft {
            repository: "yournook/other".to_owned(),
            ..drafted.clone()
        };
        assert_eq!(
            fixture.open(&elsewhere).unwrap_err().to_string(),
            "the issue would go to yournook/app, not to yournook/other as shown, so nothing was \
             sent; look at it again"
        );
        let no_note = IssueDraft {
            run: 2,
            ..drafted.clone()
        };
        assert_eq!(
            fixture.open(&no_note).unwrap_err().to_string(),
            "the agent of task 1 left no note in run 2"
        );
        assert_eq!(
            fixture.github.opened_issues(),
            Vec::<serde_json::Value>::new()
        );

        // The text was kept, and is sent once GitHub takes it.
        assert_eq!(fixture.open(&drafted).unwrap(), opened(61));
    }

    #[test]
    fn the_text_says_where_the_note_is_from_and_whether_it_is_cut() {
        let fixture = Fixture::new();
        let mut details = fixture.details();
        let pull_request = |url: &str| PullRequest {
            number: 40,
            url: url.to_owned(),
            title: "Send the mail".to_owned(),
            commit: "c0ffee".to_owned(),
        };
        details.pull_request = Some(pull_request("https://github.com/yournook/app/pull/40"));
        let body = draft(fixture.repo.path(), &details, Some(1)).unwrap().body;
        assert!(
            body.ends_with("`nook/1`. Its pull request is #40.\n"),
            "{body}"
        );

        // One in another repository means nothing there.
        details.pull_request = Some(pull_request("https://github.com/other/app/pull/40"));
        let body = draft(fixture.repo.path(), &details, Some(1)).unwrap().body;
        assert_eq!(body, BODY);

        let note = details.agent_runs[0].note.as_mut().unwrap();
        note.is_cut = true;
        let body = draft(fixture.repo.path(), &details, None).unwrap().body;
        assert!(
            body.starts_with("The retry can hang\nin the mailer.\n\nThe note is cut here. The agent wrote more.\n\n---\n"),
            "{body}"
        );

        let error = draft(fixture.repo.path(), &details, Some(2)).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the agent of task 1 left no note in run 2"
        );
        details.agent_runs[0].note = None;
        let error = draft(fixture.repo.path(), &details, None).unwrap_err();
        assert_eq!(error.to_string(), "the agent of task 1 left no note");
    }

    #[test]
    fn a_path_in_the_home_folder_is_found_once_and_others_are_not() {
        let home = Path::new("/Users/mika");
        let text = "Look at /Users/mika/src/app/main.rs:12 and (`/Users/mika/.nook`).\n\
                    Not /Users/mikael/x, /tmp/x or ~/x. Again /Users/mika/src/app/main.rs:12";
        assert_eq!(
            home_paths(text, home),
            ["/Users/mika/src/app/main.rs:12", "/Users/mika/.nook"]
        );
        assert_eq!(
            home_paths("at /Users/mika", Path::new("/Users/mika/")),
            ["/Users/mika"]
        );
        assert_eq!(home_paths("/a/b /x", Path::new("/")), Vec::<String>::new());
        // A home of two characters is a home.
        assert_eq!(home_paths("/h/x", Path::new("/h")), ["/h/x"]);
    }
}
