//! The commits that the branch of a task has besides those that Nook recorded.
//!
//! A person can correct a task in its worktree and commit that. The gates have not seen such a
//! commit, so nothing that is known about the task holds for it. Nook says that it is there, and a
//! recheck takes it over: it becomes the commit of the task, and the gates run on it.
//!
//! Git does not say who made a commit: the agent works with the name of the user. So Nook records
//! where the branch is as soon as a step of a run is [over](BranchLeft), before anybody can see that
//! the task has ended. What comes later is by a person, unless something of the run [may still have
//! run](BranchLeft::is_quiet), or the commits were rewritten: a rebase gives those of the agent new
//! hashes too. What the base branch has is by neither, and is not listed.

pub(crate) mod event;
pub(crate) mod left;
pub(crate) mod pushed;
pub(crate) mod start;

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::bases::there;
use crate::branch::resolve_branch;
#[cfg(doc)]
use crate::event::BranchLeft;
use crate::event::CommitsFound;
use crate::git::git;
use crate::prepared::made::{LeftOut, is_below};
use crate::task::history::{AgentLeft, History};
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
    /// The commits that Nook did not record and that the base branch does not have, the oldest
    /// first. A merge is one commit. Only the newest are named if there are very many.
    pub commits: Vec<NewCommit>,
    /// How many there are.
    pub count: usize,
    /// Whether the branch also has commits of the base branch that came without a merge commit, for
    /// example with a rebase.
    pub from_base: bool,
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
    /// Why the gates have not started by themselves yet, although a person has pushed the commits.
    /// Nook tries again.
    pub push_waits: Option<String>,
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
            let how = if self.count == 0 && !self.from_base {
                "moved back"
            } else {
                "rewritten"
            };
            format!("the branch was {how}")
        } else if self.count == 0 {
            "newer commits of the base branch".to_owned()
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

    /// Why the pull request `number`, which has the recorded commit, is not merged without this, or
    /// `None` if the board says nothing about it either. The task is closed after a merge, and
    /// nobody could take it over anymore.
    pub(crate) fn why_not_merged(&self, number: u64) -> Option<String> {
        let what = self.note()?;
        let (them, are) = if self.is_rewritten() || self.count == 1 {
            ("it", "is")
        } else {
            ("them", "are")
        };
        let what = if self.is_rewritten() {
            format!("{what} since pull request #{number} was pushed")
        } else {
            format!("the branch has {what} that {are} not in pull request #{number}")
        };
        Some(format!(
            "{what}; let the gates run on {them} with c, or undo {them}"
        ))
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
        let are_named = self.count > 0 && self.commits.len() == self.count;
        are_named && self.commits.iter().all(|commit| commit.by == by)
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

/// Finds what the branch `branch` of the repository `repo` has besides what the `history` of its task
/// says: nothing, also if it is certain that there is no such branch. `base` is the base branch of the
/// project, if that is known. Without it, nobody is named for what came after the last run.
///
/// # Errors
///
/// Fails if Git cannot tell.
pub(crate) fn find(
    repo: &Path,
    base: Option<&str>,
    branch: &str,
    history: &History,
) -> Result<CommitsFound, Error> {
    let commit = match resolve_branch(repo, branch) {
        Err(Error::BranchNotFound { .. }) => None,
        resolved => Some(resolved?),
    };
    let recorded = history.recorded_commit();
    let has: Vec<_> = recorded.into_iter().chain(commit.as_deref()).collect();
    let kept = kept(repo, history, &has)?;
    let moved = recorded.zip(commit).filter(|(from, to)| from != to);
    let Some((recorded, commit)) = moved else {
        return Ok(CommitsFound {
            by_hand: None,
            kept,
            without_base: false,
        });
    };
    let base = base.map(|base| refs_of_base(repo, base)).transpose()?;
    let base = base.filter(|refs| !refs.is_empty());
    let without_base = base.is_none();
    let by_hand = match &history.by_hand {
        // It was perhaps found with the base, and then it says more.
        Some(known) if without_base && known.commit == commit => known.clone(),
        _ => look(repo, base, (recorded, commit), history)?,
    };
    Ok(CommitsFound {
        by_hand: Some(Box::new(by_hand)),
        kept,
        without_base,
    })
}

/// The [commits](History::commits_by_hand) of the `history` that one of the commits `has` contains.
/// The others are no part of the task anymore. This is the only place that decides that.
pub(crate) fn kept(repo: &Path, history: &History, has: &[&str]) -> Result<Vec<NewCommit>, Error> {
    let known = &history.commits_by_hand;
    let hashes: Vec<_> = known.iter().map(|it| it.line.hash.as_str()).collect();
    let kept = contained(repo, &hashes, has)?;
    let kept = known.iter().filter(|it| kept.contains(&it.line.hash));
    Ok(kept.cloned().collect())
}

/// Those of the commits `hashes` that one of the commits `has` contains. The repository `repo` has
/// all of `has`.
pub(crate) fn contained(
    repo: &Path,
    hashes: &[&str],
    has: &[&str],
) -> Result<HashSet<String>, Error> {
    if hashes.is_empty() || has.is_empty() {
        return Ok(HashSet::new());
    }
    let list = |options: &[&str], from: &[&str]| -> Result<HashSet<String>, Error> {
        let listed = git(repo, ["rev-list"]).args(options).args(from).text()?;
        Ok(listed.lines().map(str::to_owned).collect())
    };
    // Git may have deleted one that no branch has.
    let there = list(&["--no-walk", "--ignore-missing", has[0]], hashes)?;
    let hashes = hashes.iter().copied().filter(|hash| there.contains(*hash));
    let from: Vec<_> = { hashes.clone().chain(["--not"]) }
        .chain(has.iter().copied())
        .collect();
    let gone = list(&[], &from)?;
    let kept = hashes.filter(|hash| !gone.contains(*hash));
    Ok(kept.map(str::to_owned).collect())
}

/// What the branch has that is at `commit` instead of at the `recorded` one. `base` is what the
/// repository has of the base branch, if that is known.
fn look(
    repo: &Path,
    base: Option<Vec<String>>,
    (recorded, commit): (&str, String),
    history: &History,
) -> Result<ByHand, Error> {
    let knows_base = base.is_some();
    let mut in_base = base.unwrap_or_default();
    in_base.extend(history.bases.on_github(repo)?);
    in_base.extend(there(repo, &history.base_merges)?);
    let new = |from: &str| Range::new(from, &commit).without(&in_base);
    let lost = lines(repo, &Range::new(&commit, recorded))?.into_iter();
    let lost: Vec<_> = lost.map(|(line, _)| line).collect();
    let later = match &history.left {
        // Otherwise a commit that is later can be one of the agent with another hash.
        Some(left)
            if left.is_quiet
                && lost.is_empty()
                && knows_base
                && hashes(repo, &Range::new(&commit, &left.commit))?.is_empty() =>
        {
            hashes(repo, &new(&left.commit))?
        }
        _ => HashSet::new(),
    };
    let after_agent = match &history.agent_left {
        Some(AgentLeft {
            commit: left,
            is_certain: true,
        }) => Some(hashes(repo, &new(left))?),
        _ => None,
    };
    // Nook commits what is left before it drops a task, and that drop can be refused.
    let by = |hash: &String, is_by_nook: bool| match history.made_by.get(hash) {
        // What a later run leaves says nothing about it.
        Some(&by) => by,
        None if later.contains(hash) && !is_by_nook => CommitBy::Person,
        None if after_agent.as_ref().is_some_and(|it| !it.contains(hash)) => CommitBy::Agent,
        None => CommitBy::Unknown,
    };
    let commits = lines(repo, &new(recorded))?.into_iter();
    let commits = commits.map(|(line, is_by_nook)| NewCommit {
        by: by(&line.hash, is_by_nook),
        line,
    });
    let commits = commits.collect();
    let count = self::count(repo, &new(recorded))?;
    let from_base = self::count(repo, &Range::new(recorded, &commit))? > count;
    let agent_left = history.agent_left.as_ref();
    Ok(ByHand {
        after_run: agent_left.is_none_or(|left| left.commit != commit),
        commit,
        commits,
        count,
        from_base,
        lost,
    })
}

/// The newest commits of the branch `base` that the repository `repo` has: here, and on GitHub as it
/// was fetched last. Empty if there is no such branch.
fn refs_of_base(repo: &Path, base: &str) -> Result<Vec<String>, Error> {
    let [here, on_github] = ["heads", "remotes/origin"].map(|dir| format!("refs/{dir}/{base}"));
    let format = "--format=%(objectname)";
    let refs = git(repo, ["for-each-ref", format, &here, &on_github]).text()?;
    Ok(refs.lines().map(str::to_owned).collect())
}

/// Which commits Git goes through.
struct Range(Vec<String>);

impl Range {
    /// Those of `to` that `from` does not have.
    fn new(from: &str, to: &str) -> Self {
        Self(vec![to.to_owned(), format!("^{from}")])
    }

    fn without(mut self, others: &[String]) -> Self {
        let others = others.iter().map(|other| format!("^{other}"));
        self.0.extend(others);
        self
    }
}

/// What Git prints for each commit of `range`, the newest first.
fn walk(repo: &Path, options: &[&str], range: &Range) -> Result<Vec<String>, Error> {
    let max = format!("--max-count={MAX_NAMED}");
    git(repo, ["-c", "log.showSignature=false", "log", "-z"])
        .args(["--first-parent", "--encoding=UTF-8", &max])
        .args(options)
        .args(&range.0)
        .args(["--"])
        .entries()
}

/// Each commit, and whether Nook made it.
fn lines(repo: &Path, range: &Range) -> Result<Vec<(CommitLine, bool)>, Error> {
    let text = |text: &str| one_line(&text.chars().take(MAX_TEXT).collect::<String>());
    // The text of a person is last, because it can have the separator in it.
    let format = "--format=%H%x1f%(trailers:key=Nook-Task,valueonly)%x1f%an%x1f%s";
    walk(repo, &["--reverse", format], range)?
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

fn hashes(repo: &Path, range: &Range) -> Result<HashSet<String>, Error> {
    let found = walk(repo, &["--format=%H"], range)?;
    Ok(found.into_iter().collect())
}

fn count(repo: &Path, range: &Range) -> Result<usize, Error> {
    let count = git(repo, ["rev-list", "--count", "--first-parent"]);
    let count = count.args(&range.0).args(["--"]).line()?;
    let count = count.unwrap_or_default().parse();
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
        ..WorktreeNow::default()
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
            from_base: true,
            lost: vec![sample_line("c0ffee", "Add the name")],
            after_run: true,
        }
    }
}

#[cfg(test)]
mod tests;
