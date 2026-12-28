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
use std::path::{Path, PathBuf};

use super::submodules::{ensure_readable, git_in, git_of};
use crate::Error;
use crate::error::describe;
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

/// Where `HEAD` was before Git last moved it far.
const ORIG_HEAD: &str = "ORIG_HEAD";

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

/// The commits that only `git_dir`, that of a worktree, names, without those to which another one of
/// them leads. Nothing else of the repository `common_dir` leads to them, and neither did its
/// `branch` at any time.
///
/// # Errors
///
/// Fails if git fails, and if a ref or a reflog cannot be read, which Git leaves out silently. A
/// [damaged](Notes::damaged) note is [`Error::Refused`], which names those commits too.
pub(super) fn only_in(
    git_dir: &Path,
    common_dir: &Path,
    branch: &str,
) -> Result<Vec<String>, Error> {
    read_if_exists(&common_dir.join("logs/refs/heads").join(branch))?;
    let notes = Notes::read(
        &[&PUT_ASIDE[..], &[ORIG_HEAD]].concat(),
        git_dir,
        common_dir,
    )?;
    let in_worktree = |args: &[&str]| git(git_dir, args).env("GIT_DIR", git_dir);
    let lost = once_at(in_worktree, &format!("refs/heads/{branch}"))
        .and_then(|stay| named_only_in(git_dir, common_dir, notes.commits, stay));
    match notes.damaged {
        Some(file) => Err(damaged(&file, common_dir, lost)),
        None => lost,
    }
}

/// The commits that `git_dir` names, with those that it `noted`, and to which no ref of the
/// repository `common_dir` leads, nor `stay`, more arguments of `git rev-list`. Whoever keeps these
/// keeps all: a commit to which another one of them leads is left out, however many there are.
fn named_only_in(
    git_dir: &Path,
    common_dir: &Path,
    noted: BTreeSet<String>,
    stay: impl IntoIterator<Item = String>,
) -> Result<Vec<String>, Error> {
    // Where the refs and the reflogs are, in the one format or in the other.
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
    let lost = lost.args(["--not", "--single-worktree", "--all"]);
    let lost = lost.args(stay).text()?;
    let newest = lost.lines().filter(|line| !line.contains(' '));
    Ok(newest.map(str::to_owned).collect())
}

/// The commits that files of `repository` name besides the refs, as far as it still has them: what
/// was [put aside](put_aside), and `ORIG_HEAD`.
///
/// # Errors
///
/// Fails if nobody can tell. A [damaged](Notes::damaged) note is [`Error::Refused`].
pub(super) fn noted(repository: &Path) -> Result<BTreeSet<String>, Error> {
    let names = [&PUT_ASIDE[..], &[ORIG_HEAD]].concat();
    let notes = Notes::read(&names, repository, repository)?;
    match notes.damaged {
        // The refs and the reflogs are looked at again once it is gone.
        Some(file) => Err(damaged(&file, repository, Ok(Vec::new()))),
        None => Ok(notes.commits),
    }
}

/// The commit with the changes that Git put aside in the worktree of `git_dir`, if no ref of the
/// repository `common_dir` leads to it.
///
/// # Errors
///
/// Fails if nobody can tell. A [damaged](Notes::damaged) note is [`Error::Refused`], which names
/// the commits that would be lost too.
pub(super) fn put_aside(git_dir: &Path, common_dir: &Path) -> Result<Option<String>, Error> {
    let aside = Notes::read(&PUT_ASIDE, git_dir, common_dir)?;
    if let Some(file) = aside.damaged {
        let mut noted = aside.commits;
        let lost = Notes::read(&[ORIG_HEAD], git_dir, common_dir).and_then(|other| {
            noted.extend(other.commits);
            // The reflog of each branch stays.
            named_only_in(git_dir, common_dir, noted, ["--reflog".to_owned()])
        });
        return Err(damaged(&file, common_dir, lost));
    }
    for commit in aside.commits {
        let newest = ["rev-list", "--max-count=1", &commit, "--not"];
        let newest = git(common_dir, newest).env("GIT_DIR", common_dir);
        let lost = newest.args(["--single-worktree", "--all"]).line()?;
        if lost.is_some() {
            return Ok(lost);
        }
    }
    Ok(None)
}

/// What files of a Git directory say about commits.
struct Notes {
    /// The commits that they name and that the repository still has.
    commits: BTreeSet<String>,
    /// The first of them that names none, as after a full disk. It stays so until a person deletes
    /// it.
    damaged: Option<PathBuf>,
}

impl Notes {
    /// Those in the files `names` of `git_dir`, whose objects are in the repository `common_dir`.
    ///
    /// # Errors
    ///
    /// Fails if one cannot be read now.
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

/// The error for a person that `file`, in which Git notes a commit of `repository`, is
/// [damaged](Notes::damaged). It says what they can do, and names the commits `lost`, which are
/// known and would go too. What damaged the file can also have damaged what names those, and then it
/// says that nobody knows them.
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

/// What Git has begun in the worktree of `git_dir` and not finished, such as a merge.
///
/// # Errors
///
/// Fails if nobody can tell.
pub(crate) fn unfinished(git_dir: &Path) -> Result<Option<&'static str>, Error> {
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
