//! The commits that the branch of a task has besides those that Nook recorded.
//!
//! A person can correct a task in its worktree and commit that. The gates have not seen such a
//! commit, so nothing that is known about the task holds for it. Nook says that it is there, and a
//! recheck takes it over: it becomes the commit of the task, and the gates run on it.
//!
//! Git does not say who made a commit: the agent works with the name of the user. So Nook records
//! where the branch is when a run is [over](BranchLeft). What comes later is by a person, unless
//! something of the run [may still have run](BranchLeft::is_quiet).

pub(crate) mod event;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tokio::task::spawn_blocking;

use crate::Error;
use crate::branch::resolve_branch;
#[cfg(doc)]
use crate::event::BranchLeft;
use crate::event::{CommitsFound, Event};
use crate::git::git;
use crate::prepared::made::{LeftOut, is_below};
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskState};
use crate::task_git::TaskGit;
use crate::text::one_line;
use crate::worktree::unfinished;

/// How many commits are named at most, the newest ones.
const MAX_NAMED: usize = 100;

/// How many files [`WorktreeNow`] names at most.
const MAX_FILES: usize = 10;

/// How much of an author or a subject is kept, in characters.
const MAX_TEXT: usize = 200;

/// What the branch of a task has besides the commit that Nook recorded last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByHand {
    /// The commit of the branch.
    pub commit: String,
    /// The commits that Nook did not record, the oldest first. A merge is one commit. Only the
    /// newest are named if there are very many.
    pub commits: Vec<NewCommit>,
    /// How many there are.
    pub count: usize,
    /// The commits that Nook recorded and that the branch does not have anymore, the oldest first.
    pub lost: Vec<CommitLine>,
    /// Whether the branch may have moved after the agent had ended. If not, the last run began with
    /// all of it or left it, and did not get as far as its gates.
    pub after_run: bool,
}

/// A commit in one line for a person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitLine {
    /// The full hash.
    pub hash: String,
    /// The name of the author, safe to print in a terminal.
    pub author: String,
    /// The subject, safe to print in a terminal.
    pub subject: String,
}

/// A commit that Nook did not record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewCommit {
    #[serde(flatten)]
    pub line: CommitLine,
    pub by: CommitBy,
}

/// Who made a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitBy {
    /// A person, after the run was over.
    Person,
    /// The agent, or whoever committed while it ran.
    Agent,
    /// Nook cannot tell.
    Unknown,
}

/// What keeps a recheck from taking over the commits of a task, and what it would not take over.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeNow {
    /// The files with changes that are not committed, without ignored ones, at most ten.
    pub uncommitted: Vec<String>,
    /// How many more there are.
    pub more: usize,
    /// That another branch is checked out, or that a merge or a rebase is not finished.
    pub in_the_way: Option<String>,
    /// Why Nook does not know any of this, or whether there are new commits.
    pub not_known: Option<String>,
}

impl CommitLine {
    /// Such as `1f3c5a7 Correct the name (Ada)`.
    #[must_use]
    pub fn describe(&self) -> String {
        let hash = self.hash.get(..7).unwrap_or(&self.hash);
        format!("{hash} {} ({})", self.subject, self.author)
    }
}

impl CommitBy {
    /// Who that is, for a person.
    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            Self::Person => "by you",
            Self::Agent => "by the agent",
            Self::Unknown => "Nook cannot tell by whom",
        }
    }
}

impl ByHand {
    /// What there is, such as `2 commits by you`.
    #[must_use]
    pub fn describe(&self) -> String {
        let plural = if self.count == 1 { "" } else { "s" };
        let count = self.count;
        if self.is_rewritten() {
            let how = if self.count == 0 {
                "moved back"
            } else {
                "rewritten"
            };
            format!("the branch was {how}")
        } else if self.is_all_by(CommitBy::Person) {
            format!("{count} commit{plural} by you")
        } else if self.is_all_by(CommitBy::Agent) {
            format!("{count} commit{plural} by the agent")
        } else {
            format!("{count} newer commit{plural}")
        }
    }

    /// What the board says about it, or `None` if all of it is what the agent committed in a run
    /// that did not get as far as its gates. Only the details say that.
    #[must_use]
    pub fn note(&self) -> Option<String> {
        let is_own = !self.after_run && !self.is_rewritten() && self.is_all_by(CommitBy::Agent);
        (!is_own).then(|| self.describe())
    }

    /// Whether the branch does not have the commit anymore that Nook recorded.
    #[must_use]
    pub fn is_rewritten(&self) -> bool {
        !self.lost.is_empty()
    }

    /// Whether a person has to say once more that they want this: something is lost with it, or Nook
    /// cannot tell whether all of it is their work.
    #[must_use]
    pub fn needs_a_yes(&self) -> bool {
        self.is_rewritten() || !self.is_all_by(CommitBy::Person)
    }

    fn is_all_by(&self, by: CommitBy) -> bool {
        self.commits.len() == self.count && self.commits.iter().all(|commit| commit.by == by)
    }
}

impl WorktreeNow {
    /// Whether there is nothing to say.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The files that are not committed, on one line.
    #[must_use]
    pub fn describe_uncommitted(&self) -> Option<String> {
        let mut files = self.uncommitted.clone();
        if self.more > 0 {
            files.push(format!("and {} more", self.more));
        }
        (!files.is_empty()).then(|| files.join(", "))
    }
}

impl Task {
    /// Whether commits that its branch gets now can be taken over: it has ended, and nobody has
    /// closed it.
    #[must_use]
    pub fn takes_commits(&self) -> bool {
        matches!(
            self.state,
            TaskState::NeedsReview | TaskState::Passed | TaskState::Failed | TaskState::Error
        )
    }
}

/// What the branch `branch` of the repository `repo` has besides what the `history` of its task
/// says, or `None` if there is nothing, also if it is certain that there is no such branch.
///
/// # Errors
///
/// Fails if Git cannot tell.
pub(crate) fn look(repo: &Path, branch: &str, history: &History) -> Result<Option<ByHand>, Error> {
    let Some(recorded) = history.recorded_commit() else {
        return Ok(None);
    };
    let commit = match resolve_branch(repo, branch) {
        Err(Error::BranchNotFound { .. }) => return Ok(None),
        resolved => resolved?,
    };
    if commit == recorded {
        return Ok(None);
    }
    let left = history.left.as_ref();
    let later = match left {
        Some(left) => hashes(repo, &left.commit, &commit)?,
        None => HashSet::new(),
    };
    // The gates run after the agent, and a person can commit meanwhile.
    let had_gates = history.found.commit.is_some();
    let is_by_agent = history.agent_ran_last() && !had_gates;
    let is_quiet = left.is_some_and(|left| left.is_quiet);
    // Nook commits what is left before it drops a task, and that drop can be refused.
    let by = |hash: &String, is_by_nook: bool| match history.made_by.get(hash) {
        // What a later run leaves says nothing about it.
        Some(&by) => by,
        None if is_quiet && later.contains(hash) && !is_by_nook => CommitBy::Person,
        None if is_quiet && !later.contains(hash) && is_by_agent => CommitBy::Agent,
        None => CommitBy::Unknown,
    };
    let commits = lines(repo, recorded, &commit)?.into_iter();
    let commits: Vec<_> = commits
        .map(|(line, is_by_nook)| NewCommit {
            by: by(&line.hash, is_by_nook),
            line,
        })
        .collect();
    let lost = lines(repo, &commit, recorded)?.into_iter();
    let count = count(repo, recorded, &commit)?;
    Ok(Some(ByHand {
        lost: lost.map(|(line, _)| line).collect(),
        after_run: had_gates || left.is_none_or(|left| left.commit != commit),
        commit,
        commits,
        count,
    }))
}

/// Records what the branch of `task`, whose agent starts next, has besides the recorded commit. A
/// person can have committed while the task waited or was prepared, and nobody could tell later.
///
/// # Errors
///
/// Fails if Git cannot tell, or nothing can be recorded.
pub(crate) async fn note_before_agent(
    store: &mut EventStore,
    repo: PathBuf,
    task: &Task,
) -> Result<(), Error> {
    let (history, branch) = (store.history(task.id)?, task.branch.clone());
    let known = history.by_hand.clone();
    let looked = spawn_blocking(move || look(&repo, &branch, &history));
    let found = looked.await.expect("reading the branch does not panic")?;
    if found == known {
        return Ok(());
    }
    let by_hand = found.map(Box::new);
    store.record(task.id, Event::CommitsFound(CommitsFound { by_hand }))
}

/// What Git prints for each commit from `to` back to what `from` has too, the newest first.
fn walk(repo: &Path, options: &[&str], from: &str, to: &str) -> Result<Vec<String>, Error> {
    let max = format!("--max-count={MAX_NAMED}");
    git(repo, ["-c", "log.showSignature=false", "log", "-z"])
        .args(["--first-parent", "--encoding=UTF-8", &max])
        .args(options)
        .args([&format!("{from}..{to}"), "--"])
        .entries()
}

/// Each commit, and whether Nook made it.
fn lines(repo: &Path, from: &str, to: &str) -> Result<Vec<(CommitLine, bool)>, Error> {
    let text = |text: &str| one_line(&text.chars().take(MAX_TEXT).collect::<String>());
    // The text of a person is last, because it can have the separator in it.
    let format = "--format=%H%x1f%(trailers:key=Nook-Task,valueonly)%x1f%an%x1f%s";
    walk(repo, &["--reverse", format], from, to)?
        .iter()
        .map(|entry| {
            let fields: Vec<_> = entry.splitn(4, '\u{1f}').collect();
            let [hash, task, author, subject] = fields[..] else {
                return Err(Error::git("log", "unexpected output"));
            };
            let line = CommitLine {
                hash: hash.to_owned(),
                author: text(author),
                subject: text(subject),
            };
            Ok((line, !task.trim().is_empty()))
        })
        .collect()
}

fn hashes(repo: &Path, from: &str, to: &str) -> Result<HashSet<String>, Error> {
    let found = walk(repo, &["--format=%H"], from, to)?;
    Ok(found.into_iter().collect())
}

fn count(repo: &Path, from: &str, to: &str) -> Result<usize, Error> {
    let range = format!("{from}..{to}");
    let count = ["rev-list", "--count", "--first-parent", &range, "--"];
    let count = git(repo, count).line()?.unwrap_or_default();
    let count = count.parse();
    count.map_err(|_| Error::git("rev-list", "unexpected output"))
}

/// What keeps the commits of `branch` from being taken over in the worktree of `git`, if something
/// does: another branch is checked out, or something is not finished there.
fn in_the_way(git: &TaskGit, branch: &str) -> Result<Option<String>, Error> {
    // First, because no branch is checked out during a rebase.
    if let Some(what) = unfinished(git.git_dir())? {
        return Ok(Some(format!("a {what} is not finished in the worktree")));
    }
    match git.ensure_on_branch(branch) {
        Err(Error::Refused { text }) => Ok(Some(one_line(&text))),
        looked => looked.map(|()| None),
    }
}

/// Fails unless the worktree of `git` has `branch` checked out and holds exactly its `commit`,
/// besides what is `left_out`.
///
/// # Errors
///
/// Says what is in the way, or which files are not committed.
pub(crate) fn ensure_all_committed(
    git: &TaskGit,
    branch: &str,
    commit: &str,
    left_out: &LeftOut,
) -> Result<(), Error> {
    if let Some(what) = in_the_way(git, branch)? {
        return Err(Error::refused(what));
    }
    git.ensure_matches(commit, left_out)
}

/// How the worktree of `git`, which is that of a task on `branch`, is now.
pub(crate) fn worktree_now(
    git: &TaskGit,
    branch: &str,
    left_out: &LeftOut,
) -> Result<WorktreeNow, Error> {
    let left_out = left_out.paths_in(git.worktree());
    let mut uncommitted = git.uncommitted()?.changes;
    uncommitted.retain(|change| {
        let untracked = change.strip_prefix("?? ");
        !untracked.is_some_and(|path| is_below(&left_out, Path::new(path)))
    });
    let more = uncommitted.len().saturating_sub(MAX_FILES);
    let files = uncommitted.iter().take(MAX_FILES);
    Ok(WorktreeNow {
        // Two letters for how it changed and a space are before the path.
        uncommitted: files
            .map(|change| one_line(change.get(3..).unwrap_or(change)))
            .collect(),
        more,
        in_the_way: in_the_way(git, branch)?,
        not_known: None,
    })
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{ByHand, CommitBy, CommitLine, NewCommit};

    pub(crate) fn sample_line(hash: &str, subject: &str) -> CommitLine {
        CommitLine {
            hash: hash.to_owned(),
            author: "Ada".to_owned(),
            subject: subject.to_owned(),
        }
    }

    pub(crate) fn sample_by_hand() -> ByHand {
        ByHand {
            commit: "ba5eba11".to_owned(),
            commits: vec![NewCommit {
                line: sample_line("ba5eba11", "Correct the name"),
                by: CommitBy::Person,
            }],
            count: 1,
            lost: vec![sample_line("c0ffee", "Add the name")],
            after_run: true,
        }
    }
}

#[cfg(test)]
mod tests;
