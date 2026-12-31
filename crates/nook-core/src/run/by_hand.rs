//! The commits that the branch of a task has besides those that Nook recorded.
//!
//! A person can correct a task in its worktree and commit that. The gates have not seen such a
//! commit, so nothing that is known about the task holds for it. Nook says that it is there, and a
//! recheck takes it over: it becomes the commit of the task, and the gates run on it.
//!
//! Git does not say who made a commit: the agent works with the name of the user. So Nook records
//! where the branch is as soon as a step of a run is [over](nook_protocol::event::BranchLeft),
//! before anybody can see that the task has ended. What comes later is by a person, unless
//! something of the run [may still have run](nook_protocol::event::BranchLeft::is_quiet), or the
//! commits were rewritten: a rebase gives those of the agent new hashes too. What the base branch
//! has is by neither, and is not listed.

use std::collections::HashSet;
use std::path::Path;
use std::thread;

use nook_protocol::event::CommitsFound;
use nook_protocol::text::one_line;

use crate::Error;
use crate::records::task::history::{AgentLeft, History};
use crate::repository::bases::there;
use crate::repository::branch::resolve_branch;
use crate::repository::git::git;
use crate::repository::prepared::made::{LeftOut, is_below};
use crate::repository::task_git::TaskGit;
use crate::run::worktree::unfinished;

pub use nook_protocol::by_hand::*;

pub mod event;
pub(crate) mod left;
pub(crate) mod start;

/// How many commits are named at most, the newest ones.
const MAX_NAMED: usize = 100;

/// How many files [`WorktreeNow`] names at most.
const MAX_FILES: usize = 10;

/// How much of an author or a subject is kept, in characters.
const MAX_TEXT: usize = 200;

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
    if known.is_empty() || has.is_empty() {
        return Ok(Vec::new());
    }
    let list = |options: &[&str], from: &[&str]| -> Result<HashSet<String>, Error> {
        let listed = git(repo, ["rev-list"]).args(options).args(from).text()?;
        Ok(listed.lines().map(str::to_owned).collect())
    };
    // Git may have deleted one that no branch has.
    let hashes: Vec<_> = known.iter().map(|it| it.line.hash.as_str()).collect();
    let there = list(&["--no-walk", "--ignore-missing", has[0]], &hashes)?;
    let hashes = hashes.into_iter().filter(|hash| there.contains(*hash));
    let from: Vec<_> = hashes.chain(["--not"]).chain(has.iter().copied()).collect();
    let gone = list(&[], &from)?;
    let is_kept = |hash: &String| there.contains(hash) && !gone.contains(hash);
    let kept = known.iter().filter(|it| is_kept(&it.line.hash));
    Ok(kept.cloned().collect())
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
pub(crate) fn refs_of_base(repo: &Path, base: &str) -> Result<Vec<String>, Error> {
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

/// How the worktree of `git`, which is that of a task on `branch`, is now. A person waits for it, so
/// one thread more asks Git at the same time. No [step](crate::run::git_step) may run this, because
/// that Git would not be stopped with it.
pub(crate) fn worktree_now(
    git: &TaskGit,
    branch: &str,
    left_out: &LeftOut,
) -> Result<WorktreeNow, Error> {
    let left_out = left_out.paths_in(git.worktree());
    let (uncommitted, in_the_way) = thread::scope(|scope| {
        let in_the_way = scope.spawn(|| in_the_way(git, branch));
        let uncommitted = git.uncommitted();
        (uncommitted, in_the_way.join().expect("it does not panic"))
    });
    let mut uncommitted = uncommitted?.changes;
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
        in_the_way: in_the_way?,
        ..WorktreeNow::default()
    })
}

#[cfg(test)]
mod tests;
