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
    // It solves a conflict after this note, and its next one would seem to have the issue.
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
mod tests;
