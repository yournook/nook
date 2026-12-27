//! The commits that only the Git directory of a worktree names, which goes with it.
//!
//! The objects of a commit are in the repository, but Git deletes them some time after nothing
//! names the commit anymore. A commit that somebody made on a detached `HEAD` is on no branch: only
//! the reflog of that `HEAD` has it, or a ref of the worktree itself. What the branch of the task
//! had once is in the reflog of the branch, which stays.
//!
//! Git also notes commits in files of that directory, which are in no ref and no reflog, and which
//! `git status` does not show:
//!
//! | File | Does it count? |
//! |---|---|
//! | `MERGE_AUTOSTASH`, `rebase-merge/autostash`, `rebase-apply/autostash` | [Yes](put_aside). It is what was not committed before `git merge --autostash` or `git rebase --autostash`, and nothing else has it until that ends |
//! | `ORIG_HEAD` | Yes. It is where `HEAD` was before a merge, a rebase, or a reset, also if there is no reflog |
//! | `MERGE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `REBASE_HEAD`, `BISECT_HEAD`, and all else in `rebase-merge`, `rebase-apply`, and `sequencer` | Not by itself. Something [is not finished](unfinished) then, and only a person knows what is to become of it |
//! | `FETCH_HEAD` | No. Another repository has it |
//! | `AUTO_MERGE` | No. It is a tree that Git made from two commits |

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use super::submodules::{ensure_readable, git_of};
use crate::Error;
use crate::git::{Git, git};
use crate::task_git::{file_error, read_if_exists};

/// The refs that each worktree has for itself.
const OWN_REFS: [&str; 3] = ["refs/worktree", "refs/bisect", "refs/rewritten"];

/// Where Git notes what it put aside, until it brings that back.
const PUT_ASIDE: [&str; 3] = [
    "MERGE_AUTOSTASH",
    "rebase-merge/autostash",
    "rebase-apply/autostash",
];

/// What is there only while something is not finished, with what that is.
const UNFINISHED: [(&str, &str); 7] = [
    ("MERGE_HEAD", "merge"),
    ("rebase-merge", "rebase"),
    ("rebase-apply", "rebase or git am"),
    ("CHERRY_PICK_HEAD", "cherry-pick"),
    ("REVERT_HEAD", "revert"),
    ("sequencer", "cherry-pick or revert"),
    ("BISECT_LOG", "bisect"),
];

/// How long the name of a commit is, with SHA-1 and with SHA-256.
const HASH_LENGTHS: [usize; 2] = [40, 64];

/// How many commits an error names at most.
const MAX_NAMED: &str = "--max-count=10";

/// The newest commits that only `git_dir`, that of a worktree, names. Nothing else of the repository
/// `common_dir` leads to them, and neither did its `branch` at any time.
///
/// # Errors
///
/// Fails if git fails, and if a ref or a reflog cannot be read, which Git leaves out silently.
pub(super) fn only_in(
    git_dir: &Path,
    common_dir: &Path,
    branch: &str,
) -> Result<Vec<String>, Error> {
    // Where the refs and the reflogs are, in the one format or in the other.
    for names in ["logs", "refs", "reftable"] {
        ensure_readable(&git_dir.join(names))?;
    }
    read_if_exists(&common_dir.join("logs/refs/heads").join(branch))?;
    let in_worktree = |args: &[&str]| git(git_dir, args).env("GIT_DIR", git_dir);
    let mut named = lines(in_worktree(&["for-each-ref", "--format=%(objectname)"]).args(OWN_REFS))?;
    // It can be detached, and the repository can be set to keep no reflogs.
    named.extend(in_worktree(&["rev-parse", "--verify", "--quiet", "HEAD"]).line()?);
    named.extend(once_at(in_worktree, "HEAD")?);
    named.extend(noted(git_dir, common_dir)?);
    let stay = once_at(in_worktree, &format!("refs/heads/{branch}"))?;

    // Without what is checked out in the worktrees, because this one goes.
    let lost = ["rev-list", MAX_NAMED];
    let lost = git(common_dir, lost).env("GIT_DIR", common_dir).args(named);
    let lost = lost.args(["--not", "--single-worktree", "--all"]);
    let lost = lost.args(stay).text()?;
    Ok(lost.lines().map(str::to_owned).collect())
}

/// The commits that files of `git_dir` name besides the refs, as far as the repository `common_dir`
/// still has them: what was [put aside](put_aside), and `ORIG_HEAD`.
///
/// # Errors
///
/// Fails if nobody can tell.
pub(super) fn noted(git_dir: &Path, common_dir: &Path) -> Result<BTreeSet<String>, Error> {
    let mut noted = BTreeSet::new();
    for name in PUT_ASIDE.iter().chain(&["ORIG_HEAD"]) {
        noted.extend(noted_as(name, git_dir, common_dir)?);
    }
    Ok(noted)
}

/// The commit with the changes that Git put aside in the worktree of `git_dir`, if no ref of the
/// repository `common_dir` leads to it.
///
/// # Errors
///
/// Fails if nobody can tell.
pub(super) fn put_aside(git_dir: &Path, common_dir: &Path) -> Result<Option<String>, Error> {
    for name in PUT_ASIDE {
        let Some(commit) = noted_as(name, git_dir, common_dir)? else {
            continue;
        };
        let newest = ["rev-list", "--max-count=1", &commit, "--not"];
        let newest = git(common_dir, newest).env("GIT_DIR", common_dir);
        let lost = newest.args(["--single-worktree", "--all"]).line()?;
        if lost.is_some() {
            return Ok(lost);
        }
    }
    Ok(None)
}

/// The commit that `name` in `git_dir` has, if the repository `common_dir` still has it.
///
/// # Errors
///
/// Fails if nobody can tell. That is [`Error::Refused`] if the file is damaged, because the next
/// try would find the same.
fn noted_as(name: &str, git_dir: &Path, common_dir: &Path) -> Result<Option<String>, Error> {
    let file = git_dir.join(name);
    let commit = match read_if_exists(&file)? {
        Some(content) => {
            let commit = String::from_utf8_lossy(content.trim_ascii()).into_owned();
            // Git would take the start of a hash for one that is gone.
            let is_whole = HASH_LENGTHS.contains(&commit.len());
            if !is_whole || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(Error::refused(damaged(&file)));
            }
            // Git takes an object that it cannot read for one that is gone.
            let (dir, rest) = commit.split_at(commit.len().min(2));
            read_if_exists(&common_dir.join("objects").join(dir).join(rest))?;
            commit
        }
        // In the other format, no ref is a file.
        None => name.to_owned(),
    };
    let commit = format!("{commit}^{{commit}}");
    git_of(git_dir, &["rev-parse", "--verify", "--quiet", &commit]).line()
}

/// Says that `file`, in which Git notes a commit, names none, as after a full disk, and what a
/// person can do. It stays so until they do.
fn damaged(file: &Path) -> String {
    let file = file.display();
    format!(
        "the file {file} is empty or damaged, and it can be all that named a commit with changes; \
         look for that with git fsck, which calls it a dangling commit, and with git show \
         <commit>, keep it with git branch <name> <commit>, and then delete the file, or delete it \
         at once if you need nothing of it"
    )
}

/// What Git has begun in the worktree of `git_dir` and not finished, such as a merge.
///
/// # Errors
///
/// Fails if nobody can tell.
pub(super) fn unfinished(git_dir: &Path) -> Result<Option<&'static str>, Error> {
    for (name, what) in UNFINISHED {
        let path = git_dir.join(name);
        let is_there = match fs::symlink_metadata(&path) {
            Ok(_) => true,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                // In the other format, no ref is a file.
                let find = ["rev-parse", "--verify", "--quiet", name];
                name.ends_with("_HEAD") && git_of(git_dir, &find).succeeds()?
            }
            Err(error) => return Err(file_error(&path, &error)),
        };
        if is_there {
            return Ok(Some(what));
        }
    }
    Ok(None)
}

/// Each commit at which the ref `name` ever was, as far as its reflog says.
fn once_at(in_worktree: impl Fn(&[&str]) -> Git, name: &str) -> Result<BTreeSet<String>, Error> {
    if !in_worktree(&["reflog", "exists", name]).succeeds()? {
        return Ok(BTreeSet::new());
    }
    lines(in_worktree(&["rev-list", "--walk-reflogs", name]))
}

fn lines(git: Git) -> Result<BTreeSet<String>, Error> {
    Ok(git.text()?.lines().map(str::to_owned).collect())
}

#[cfg(test)]
mod tests;
