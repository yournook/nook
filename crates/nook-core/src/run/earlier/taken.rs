//! Which of the recorded starts the branch of a task has, and which commits of the earlier tasks
//! belong to that one.
//!
//! Several starts can be recorded: one for each run that was about to make the branch, and one
//! for each update, whether the branch got it or not. There is one rule for all of them. The
//! [`newest`] start that the branch has counts, with exactly the tasks that were recorded with
//! it. History decides what is newer, and never the order in which the starts were recorded,
//! unless neither of two has the other.
//!
//! An agent can also merge a newer commit of an earlier task by itself. That is the start then,
//! but only if it has everything that the start had. Otherwise no commit has both, and the start
//! stays. Each task is at the newest of its commits whose changes the start has. So a task whose
//! newer commit the branch has and the start does not is still behind, and an update corrects
//! that.

use std::collections::BTreeMap;
use std::path::Path;

use super::event::{BuiltOn, Taken};
use crate::Error;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId};
use crate::repository::bases::{Bases, has_commit, heads, is_ancestor};
use crate::repository::git::git;
use crate::repository::task_git::TaskGit;

/// What the branch of `task` is built on by now, if that is something else than what is recorded:
/// `start` and the earlier tasks of `task`. That is so after an update, and if an agent merged
/// newer changes, also if that merge is not committed yet. `commits` has the commit of every task
/// now.
pub(crate) fn taken_since(
    git: &TaskGit,
    task: &Task,
    commits: &BTreeMap<TaskId, Option<String>>,
    history: &History,
    start: &str,
) -> Result<Option<BuiltOn>, Error> {
    let recorded = task.built_on(start);
    if recorded.of.is_empty() && history.offered.is_empty() {
        // Whatever the branch has, there is only one start, and no task whose commit could be newer.
        // But nothing else looks at each commit since the start, and one that is missing or damaged
        // must not pass.
        if git.git(["cat-file", "-e", start]).succeeds()? {
            // `merge-base` says nothing about it before Git 2.45.
            let since = format!("{start}..HEAD");
            git.git(["rev-list", "--count", &since]).text()?;
        }
        return Ok(None);
    }
    let repo = git.common_dir();
    let heads = git.git(["rev-parse"]).args(heads(git)?).text()?;
    let heads: Vec<&str> = heads.lines().collect();
    let built_on: Vec<_> = std::iter::once(&recorded).chain(&history.offered).collect();
    let starts: Vec<_> = built_on.iter().map(|it| it.start.as_str()).collect();
    // A branch that the agent moved elsewhere has none of them.
    let built_on = built_on[newest(repo, &starts, &heads)?.unwrap_or_default()];

    let now = |taken: &Taken| commits.get(&taken.task).cloned().flatten();
    let mut merged = Bases::default();
    for now in built_on.of.iter().filter_map(now) {
        // One that the start has already may be a commit from before it.
        if is_in(repo, &now, &heads)? && !is_in(repo, &now, &[&built_on.start])? {
            merged.add(Some(now));
        }
    }
    let start = merged.merged(git, &built_on.start)?;
    let mut of = Vec::new();
    for taken in &built_on.of {
        let commit = commit_in(repo, &start, &built_on.start, taken, now(taken))?;
        let task = taken.task;
        of.push(Taken { task, commit });
    }
    let found = BuiltOn {
        start,
        of,
        from_github: built_on.from_github.clone(),
    };
    Ok(Some(found).filter(|found| *found != recorded))
}

/// The commit of a task that `start` has: the one that was `taken` with the start `before`, or
/// the one that the task has `now`, if that is newer.
fn commit_in(
    repo: &Path,
    start: &str,
    before: &str,
    taken: &Taken,
    now: Option<String>,
) -> Result<Option<String>, Error> {
    let Some(now) = now.filter(|now| Some(now) != taken.commit.as_ref()) else {
        return Ok(taken.commit.clone());
    };
    if !is_in(repo, &now, &[start])?
        || !keeps_changes_of(repo, start, &now, taken.commit.as_deref())?
    {
        return Ok(taken.commit.clone());
    }
    let mut known: Vec<&str> = taken.commit.as_deref().into_iter().chain([&*now]).collect();
    // The last one counts if neither was made on top of the other. If the start had both before,
    // it was made with the one that was taken, and the task went back to the other one.
    if is_in(repo, &now, &[before])? {
        known.reverse();
    }
    let newest = newest(repo, &known, &[start])?;
    // After a squash, the start has the changes and no commit of the task.
    Ok(newest.map_or(taken.commit.clone(), |newest| {
        Some(known[newest].to_owned())
    }))
}

/// Whether `start` has the changes of `commit`, which is in its history. That is not so if a merge
/// in between left them out, as an update does that takes away what an earlier task gave up.
/// `before` is a commit of the same task whose changes `start` has, if there is one.
pub(super) fn keeps_changes_of(
    repo: &Path,
    start: &str,
    commit: &str,
    before: Option<&str>,
) -> Result<bool, Error> {
    // With a path, Git follows only the parent of a merge that has the same files as the merge. It
    // leaves out a commit that changed nothing, so the last one that did stands for `commit`.
    let last = git(repo, ["rev-list", "-1", commit, "--", "."]).text()?;
    let kept = git(repo, ["rev-list", start, "--", "."]).text()?;
    if kept.lines().any(|kept| kept == last.trim()) {
        return Ok(true);
    }
    // Git also leaves out a commit whose changes the other parent of a merge had already, such as
    // from a cherry-pick. Then the files that it changed are the same.
    let Some(before) = before else {
        return Ok(false);
    };
    let differing = |one: &str, other: &str| {
        let args = ["diff-tree", "-r", "-z", "--name-only", "--no-renames"];
        git(repo, args).args([one, other]).entries()
    };
    let changed = differing(before, commit)?;
    let others = differing(commit, start)?;
    Ok(!changed.iter().any(|path| others.contains(path)))
}

/// The place in `commits` of the newest one that one of `heads` has: none of the others that they
/// have was made on top of it. If that is so for several, it is the last of those.
///
/// # Errors
///
/// Fails if git fails.
pub(crate) fn newest(
    repo: &Path,
    commits: &[&str],
    heads: &[&str],
) -> Result<Option<usize>, Error> {
    let mut found = Vec::new();
    for (place, commit) in commits.iter().enumerate() {
        if is_in(repo, commit, heads)? {
            found.push((place, commit));
        }
    }
    // Nothing can be newer than the only one.
    if let [] | [_] = found[..] {
        return Ok(found.first().map(|(place, _)| *place));
    }
    let newest = git(repo, ["merge-base", "--independent"])
        .args(found.iter().map(|(_, commit)| commit))
        .text()?;
    let newest: Vec<&str> = newest.lines().collect();
    Ok(commits.iter().rposition(|commit| newest.contains(commit)))
}

/// Whether one of `heads` has `commit`.
fn is_in(repo: &Path, commit: &str, heads: &[&str]) -> Result<bool, Error> {
    // Git removes a merge that no branch has, such as that of an update long ago.
    if !has_commit(repo, commit)? {
        return Ok(false);
    }
    for head in heads {
        if is_ancestor(repo, commit, head)? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests;
