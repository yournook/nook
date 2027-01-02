//! The commits that only the Git directory of a worktree names, which goes with it.
//!
//! Git deletes the objects of a commit some time after nothing names it anymore. A commit that
//! somebody made on a detached `HEAD` is only in the reflog of that `HEAD`, or in a ref of the
//! worktree. Git also notes commits in files of that directory, which `git status` does not show:
//!
//! | File | Does it count? |
//! |---|---|
//! | `MERGE_AUTOSTASH`, `rebase-merge/autostash`, `rebase-apply/autostash` | [Yes](put_aside). It is what was not committed before, and nothing else has it |
//! | `ORIG_HEAD` | Yes. It is where `HEAD` was before a merge, a rebase, or a reset, also if there is no reflog |
//! | `MERGE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `REBASE_HEAD`, `BISECT_HEAD`, and all else in `rebase-merge`, `rebase-apply`, and `sequencer` | Not by itself. Something [is not finished](unfinished) then |
//! | `FETCH_HEAD` | No. Another repository has it |
//! | `AUTO_MERGE` | No. It is a tree that Git made from two commits |

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::submodules::{ensure_readable, git_in, git_of};
use crate::Error;
use crate::repository::git::{Git, git};
use crate::system::error::describe;
use crate::system::files::{file_error, read_if_exists};

const OWN_REFS: [&str; 3] = ["refs/worktree", "refs/bisect", "refs/rewritten"];

const PUT_ASIDE: [&str; 3] = [
    "MERGE_AUTOSTASH",
    "rebase-merge/autostash",
    "rebase-apply/autostash",
];

const ORIG_HEAD: &str = "ORIG_HEAD";

const UNFINISHED: [(&str, &str); 7] = [
    ("MERGE_HEAD", "merge"),
    ("rebase-merge", "rebase"),
    ("rebase-apply", "rebase or git am"),
    ("CHERRY_PICK_HEAD", "cherry-pick"),
    ("REVERT_HEAD", "revert"),
    ("sequencer", "cherry-pick or revert"),
    ("BISECT_LOG", "bisect"),
];

/// With SHA-1 and with SHA-256.
const HASH_LENGTHS: [usize; 2] = [40, 64];

/// The commits that `git_dir` names, with those that it `noted`, and to which no ref of the
/// repository `common_dir` leads, nor the reflog of a branch, which stays. A commit to which
/// another one of them leads is left out.
fn named_only_in(
    git_dir: &Path,
    common_dir: &Path,
    noted: BTreeSet<String>,
) -> Result<Vec<String>, Error> {
    for names in ["logs", "refs", "reftable"] {
        ensure_readable(&git_dir.join(names))?;
    }
    let in_worktree = |args: &[&str]| git(git_dir, args).env("GIT_DIR", git_dir);
    let mut named = lines(in_worktree(&["for-each-ref", "--format=%(objectname)"]).args(OWN_REFS))?;
    // It can be detached, and the repository can be set to keep no reflogs.
    named.extend(in_worktree(&["rev-parse", "--verify", "--quiet", "HEAD"]).line()?);
    named.extend(once_at(in_worktree, "HEAD")?);
    named.extend(noted);

    // Without what is checked out in the worktrees, because this one goes.
    // Each line has the commit, and then those of its children that are lost too.
    let lost = ["rev-list", "--children"];
    let lost = git(common_dir, lost).env("GIT_DIR", common_dir).args(named);
    let lost = lost.args(["--not", "--single-worktree", "--all", "--reflog"]);
    let lost = lost.text()?;
    let newest = lost.lines().filter(|line| !line.contains(' '));
    Ok(newest.map(str::to_owned).collect())
}

/// A [damaged](Notes::damaged) note is [`Error::Refused`].
pub(super) fn noted(repository: &Path) -> Result<BTreeSet<String>, Error> {
    let names = [&PUT_ASIDE[..], &[ORIG_HEAD]].concat();
    let notes = Notes::read(&names, repository, repository)?;
    match notes.damaged {
        // The refs and the reflogs are looked at again once it is gone.
        Some(file) => Err(damaged(&file, repository, Ok(Vec::new()))),
        None => Ok(notes.commits),
    }
}

/// The commit with the changes that Git put aside, or `None` also if a ref of the repository
/// `common_dir` leads to it. A [damaged](Notes::damaged) note is [`Error::Refused`], which names
/// the commits that would be lost too.
pub(super) fn put_aside(git_dir: &Path, common_dir: &Path) -> Result<Option<String>, Error> {
    let aside = Notes::read(&PUT_ASIDE, git_dir, common_dir)?;
    if let Some(file) = aside.damaged {
        let mut noted = aside.commits;
        let lost = Notes::read(&[ORIG_HEAD], git_dir, common_dir).and_then(|other| {
            noted.extend(other.commits);
            named_only_in(git_dir, common_dir, noted)
        });
        return Err(damaged(&file, common_dir, lost));
    }
    for commit in aside.commits {
        if is_only_at(&commit, common_dir)? {
            return Ok(Some(commit));
        }
    }
    Ok(None)
}

/// Whether no ref of the repository `common_dir` leads to `commit`, which a worktree names.
pub(super) fn is_only_at(commit: &str, common_dir: &Path) -> Result<bool, Error> {
    let newest = ["rev-list", "--max-count=1", commit, "--not"];
    let newest = git(common_dir, newest).env("GIT_DIR", common_dir);
    let newest = newest.args(["--single-worktree", "--all"]).line()?;
    Ok(newest.is_some())
}

struct Notes {
    /// Those that the repository still has.
    commits: BTreeSet<String>,
    /// The first note that names no commit, as after a full disk.
    damaged: Option<PathBuf>,
}

impl Notes {
    fn read(names: &[&str], git_dir: &Path, common_dir: &Path) -> Result<Self, Error> {
        let mut notes = Self {
            commits: BTreeSet::new(),
            damaged: None,
        };
        for &name in names {
            let file = git_dir.join(name);
            let commit = match read_if_exists(&file)? {
                Some(content) => {
                    let commit = String::from_utf8_lossy(content.trim_ascii()).into_owned();
                    // Git would take the start of a hash for one that is gone.
                    let is_whole = HASH_LENGTHS.contains(&commit.len());
                    if !is_whole || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                        notes.damaged.get_or_insert(file);
                        continue;
                    }
                    // Git takes an object that it cannot read for one that is gone.
                    let (dir, rest) = commit.split_at(2);
                    read_if_exists(&common_dir.join("objects").join(dir).join(rest))?;
                    commit
                }
                // In the other format, no ref is a file.
                None => name.to_owned(),
            };
            let commit = format!("{commit}^{{commit}}");
            let find = ["rev-parse", "--verify", "--quiet", &commit];
            notes.commits.extend(git_of(git_dir, &find).line()?);
        }
        Ok(notes)
    }
}

/// What damaged `file` can also have damaged what names the commits `lost`. Then the error says
/// that nobody knows them.
fn damaged(file: &Path, repository: &Path, lost: Result<Vec<String>, Error>) -> Error {
    let file = file.display();
    let git = git_in(repository);
    let (known, look_at) = match lost {
        Ok(lost) if lost.is_empty() => (String::new(), ""),
        Ok(lost) => {
            let known = format!(
                ", and only the Git directory around it names {}",
                lost.join(", ")
            );
            (known, "at those and ")
        }
        Err(error) => {
            let known = format!(
                ", and the Git directory around it can name more commits that nothing else does, \
                 which could not be listed ({})",
                describe(&error)
            );
            (known, "")
        }
    };
    Error::refused(format!(
        "the file {file} is empty or damaged, so nobody can tell which commit Git noted in \
         it{known}; look {look_at}at each dangling commit that {git} fsck --no-reflogs lists, with \
         {git} show <commit>, keep what you need with {git} branch <name> <commit>, and then \
         delete the file"
    ))
}

pub(crate) fn unfinished(git_dir: &Path) -> Result<Option<&'static str>, Error> {
    for (name, what) in UNFINISHED {
        let path = git_dir.join(name);
        let is_there = match fs::symlink_metadata(&path) {
            Ok(_) => true,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                // A repository can have its refs in another format, where none is a file.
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
