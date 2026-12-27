//! What is in the worktree of a task, and why each thing may go with it.
//!
//! Nobody looks at a drop by a rule, so it does not look for reasons to stay. Everything in the
//! worktree needs a reason to go, and what has none is left to a person, with its name:
//!
//! | What is there | It may go if |
//! |---|---|
//! | Something staged | `HEAD` or the commit of the drop has it as it is staged, whether Git ignores it or not |
//! | A merge, a rebase, or the like | it is finished, because the drop would end it, see [`commits`] |
//! | A commit that was checked out | something that stays leads to it, see [`commits`] |
//! | A file that Git does not ignore | the commit has it, or Nook or the setup made it and it is as recorded |
//! | A copy of Nook | it is as recorded, also if Git ignores it, see [`untouched_copies`](super::drop_task::untouched_copies) |
//! | A repository | it is a submodule, or the setup made it, and nothing in it would be lost, see [`submodules`] |
//! | Anything else that Git ignores | always |
//!
//! The last line is a decision, because nobody can tell build output from a file that is still
//! needed. So such a file is not listed, but each directory is read, also an ignored one: Git does
//! not say that a repository is in there, nor that it could not look into a directory.

use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::clean::{can_be_read, check_nothing_remains, not_removed};
use super::commits;
use super::entry::git_dir_of;
use super::rest::Keeper;
use super::submodules::{self, entries_in};
use crate::Error;
use crate::error::describe;
use crate::event::WorktreePrepared;
use crate::git::{git, listed};
use crate::prepared::made::LeftOut;
use crate::task_git::{TaskGit, dir_of, file_error, read_if_exists};

/// What a repository has directly in it, also one without files of its own.
const PARTS: [&str; 3] = ["HEAD", "objects", "refs"];

/// Why a worktree stays that has other repositories in it.
const ARE_REPOSITORIES: &str = "these are Git repositories of their own, and nobody can tell what \
                                is only in them; move them out of the worktree, or delete them if \
                                you need nothing in them";

/// The worktree of a task whose changes are in the index of `git`, but not committed yet.
#[derive(Debug)]
pub(super) struct Inventory<'a> {
    pub(super) git: &'a TaskGit,
    /// The branch of the task.
    pub(super) branch: &'a str,
    /// The tree that the commit of the drop would have.
    pub(super) tree: &'a str,
    pub(super) placed: Option<&'a WorktreePrepared>,
    pub(super) left_out: &'a LeftOut,
    /// The paths that are as Nook and the setup left them.
    pub(super) unchanged: HashSet<PathBuf>,
    pub(super) keeper: Keeper<'a>,
}

impl Inventory<'_> {
    /// Fails if something in the worktree has no proof that it may go. The caller has
    /// [checked](submodules::check) what the `submodules` have, which are the paths of those in
    /// the tree that are filled in.
    ///
    /// The error is [`Error::Refused`] if a person has to look at it. Any other one means that
    /// nobody can tell now.
    pub(super) fn check(&self, submodules: Vec<PathBuf>) -> Result<(), Error> {
        self.check_staged()?;
        let dirs = [self.git.git_dir(), self.git.common_dir()];
        check_commits(self.git.worktree(), dirs, self.branch)?;
        // First, because Git takes the files of a repository that it cannot read now for those of
        // the worktree, and the search would not know the submodules in it.
        let made = self.check_made_repositories()?;
        self.check_files()?;
        // Again, because the caller cannot say that one could not be read.
        let submodules = self.git.with_submodules(submodules)?;
        self.check_repositories(submodules.into_iter().chain(made))
    }

    /// Fails if there is a repository without a commit, for which `git add` fails. Those that the
    /// setup made are not added, and are looked at later.
    pub(super) fn check_can_add(git: &TaskGit, left_out: &LeftOut) -> Result<(), Error> {
        let worktree = git.worktree();
        let mut empty = BTreeSet::new();
        for dir in repositories_below(worktree)? {
            let path = relative(&dir, worktree);
            // What cannot be read now is looked at again when the files are added, and after it.
            let has_none = || git.has_no_commit(&path).unwrap_or_default();
            if !left_out.directories().contains(&path) && has_none() {
                empty.insert(path);
            }
        }
        if empty.is_empty() {
            return Ok(());
        }
        Err(refused(worktree, ARE_REPOSITORIES, empty))
    }

    fn refused(&self, why: &str, paths: impl IntoIterator<Item = impl AsRef<Path>>) -> Error {
        refused(self.git.worktree(), why, paths)
    }

    /// The commit is made from the files that Git does not ignore, so nothing would have what is
    /// only staged.
    fn check_staged(&self) -> Result<(), Error> {
        let lost = self.git.staged_in_no_commit(self.tree)?;
        if lost.is_empty() {
            return Ok(());
        }
        let why = "what is only staged would be lost, because the commit of a drop would not have \
                   it as it is staged; commit it, or unstage it if you do not need it";
        Err(self.refused(why, lost))
    }

    fn check_files(&self) -> Result<(), Error> {
        let ours = check_nothing_remains(self.git, &self.unchanged, self.placed)?;
        // One that is only below a recorded path is in a directory of which not every file was
        // recorded.
        let unknown = ours.iter().filter(|path| !self.unchanged.contains(*path));
        let dirs = unknown.filter_map(|path| {
            let mut dirs = path.ancestors();
            dirs.find(|dir| self.unchanged.contains(*dir))
        });
        let dirs: BTreeSet<_> = dirs.collect();
        if dirs.is_empty() {
            return Ok(());
        }
        let why = "the setup made these directories, and they are too large for Nook to note \
                   what is in them, so nobody can tell whether somebody changed it; add them to \
                   the .gitignore, or delete them if you need nothing in them";
        Err(self.refused(why, dirs))
    }

    /// Fails if something in a repository that the setup made would be lost. Returns the paths of
    /// these, and of the submodules in them.
    fn check_made_repositories(&self) -> Result<Vec<PathBuf>, Error> {
        let mut made = Vec::new();
        for dir in self.left_out.directories() {
            let pointer = self.git.worktree().join(dir).join(".git");
            match fs::symlink_metadata(&pointer) {
                Ok(_) => made.push(dir.clone()),
                // It is no repository, or something else is in its place, which counts by itself.
                Err(error)
                    if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
                Err(error) => return Err(file_error(&pointer, &error)),
            }
        }
        for repository in &made {
            let Some(changes) = self.git.uncommitted_in_repository(repository)? else {
                let why = "the setup made this repository, and nothing is committed in it, so \
                           nobody can tell what is only there; delete it if you need nothing in it";
                return Err(self.refused(why, [repository]));
            };
            if changes.is_empty() {
                continue;
            }
            let why = format!(
                "the repository {}, which the setup made, has changes that are not committed",
                repository.display()
            );
            let is_certain = |change: &String| can_be_read(self.git.worktree(), change);
            let error = self.refused(&why, &changes);
            return Err(if changes.iter().any(is_certain) {
                error
            } else {
                Error::other(error.to_string())
            });
        }
        let made = self.git.with_submodules(made)?;
        let before = self.placed.map_or_default(|placed| &*placed.in_submodules);
        submodules::check_repositories(self.git, &made, before, self.keeper)?;
        Ok(made)
    }

    /// Fails if there is another repository than the `known` ones, which were checked. Nobody
    /// would look into it, and Git says nothing about it if it is in an ignored directory.
    fn check_repositories(&self, known: impl Iterator<Item = PathBuf>) -> Result<(), Error> {
        let canonical = |path: &Path| {
            path.canonicalize()
                .map_err(|error| file_error(path, &error))
        };
        let worktree = canonical(self.git.worktree())?;
        // As the disk has the names, which can be another case than that of Git.
        let known = known.map(|path| canonical(&worktree.join(path)));
        let known: HashSet<PathBuf> = known.collect::<Result<_, _>>()?;
        let mut unknown = BTreeSet::new();
        for dir in repositories_below(&worktree)? {
            if known.contains(&dir) {
                continue;
            }
            // Of one without a `.git`, such as in the data of a test, Git commits each file, unless
            // it ignores it. It never commits what is in a `.git`.
            let around = dir.ancestors().find(|dir| known.contains(*dir));
            let around = around.unwrap_or(&worktree);
            let files = files_below(&dir)?;
            let files: Vec<_> = files.iter().map(|file| relative(file, around)).collect();
            let repository = relative(around, &worktree);
            if !self.git.are_committed(self.tree, &repository, &files)? {
                unknown.insert(relative(&dir, &worktree));
            }
        }
        if unknown.is_empty() {
            return Ok(());
        }
        Err(self.refused(ARE_REPOSITORIES, unknown))
    }
}

/// The error for a person that says `why` the `worktree` stays, and names the `paths`.
fn refused(worktree: &Path, why: &str, paths: impl IntoIterator<Item = impl AsRef<Path>>) -> Error {
    let paths = paths.into_iter();
    let paths: Vec<_> = paths
        .map(|path| path.as_ref().display().to_string())
        .collect();
    let why = format!("{why}:\n{}", listed(&paths));
    Error::refused(not_removed(worktree, &why).to_string())
}

/// Fails if something is not finished in `git_dir`, that of the `worktree`, or if only that names a
/// commit.
fn check_commits(
    worktree: &Path,
    [git_dir, common_dir]: [&Path; 2],
    branch: &str,
) -> Result<(), Error> {
    // What a person can do is said there, because a drop by them can find the same fault.
    let unclear = |error: Error| {
        let why = not_removed(worktree, &describe(&error)).to_string();
        error.reworded(why)
    };
    if let Some(what) = commits::unfinished(git_dir).map_err(unclear)? {
        let why = format!(
            "a {what} is not finished in it; finish or abort it, or drop the task yourself if you \
             need nothing of it"
        );
        return Err(Error::refused(not_removed(worktree, &why).to_string()));
    }
    let lost = commits::only_in(git_dir, common_dir, branch).map_err(unclear)?;
    if lost.is_empty() {
        return Ok(());
    }
    let why = "only its Git directory names these commits, and they are on no branch; keep one \
               with git branch <name> <commit>, or drop the task yourself if you need none of them";
    Err(refused(worktree, why, lost))
}

/// Fails if something is staged in the `worktree`, whose directory is gone, or if a commit is only
/// known there. Git still has its index and its reflog, and nothing else has what is only in there.
pub(super) fn check_gone(repo: &Path, worktree: &Path, branch: &str) -> Result<(), Error> {
    let Some(git_dir) = git_dir_of(repo, worktree)? else {
        return Ok(());
    };
    let common_dir = dir_of(repo, "--git-common-dir")?;
    check_commits(worktree, [&git_dir, &common_dir], branch)?;
    if read_if_exists(&git_dir.join("index"))?.is_none() {
        return Ok(());
    }
    // Whatever is staged as deleted is in `HEAD`.
    let staged = ["diff-index", "--cached", "--name-only", "--diff-filter=d"];
    let staged = git(repo, staged).args(["-z", "--no-ext-diff", "--ignore-submodules=dirty"]);
    let staged = staged
        .args(["HEAD", "--"])
        .env("GIT_DIR", &git_dir)
        .entries()?;
    if staged.is_empty() {
        return Ok(());
    }
    let why = format!(
        "its files are gone, but what is staged in it is not committed; read a file with git \
         --git-dir='{}' show :<path>, or drop the task yourself if you need none of them",
        git_dir.display()
    );
    Err(refused(worktree, &why, staged))
}

/// The `path`, which was found below `dir`, as it is called from there.
fn relative(path: &Path, dir: &Path) -> PathBuf {
    let relative = path.strip_prefix(dir);
    relative.expect("it was found below that").to_path_buf()
}

/// Everything below `dir` that is no directory.
fn files_below(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut files = Vec::new();
    let mut to_read = vec![dir.to_path_buf()];
    while let Some(dir) = to_read.pop() {
        for (path, is_dir) in entries_in(&dir)? {
            if is_dir {
                to_read.push(path);
            } else {
                files.push(path);
            }
        }
    }
    Ok(files)
}

/// The directories below `worktree` that are Git repositories, with a `.git` or without. Links are
/// not followed.
///
/// # Errors
///
/// Fails if a directory cannot be read, because one could be in there. Git only warns then, so its
/// commit would lack what is in the directory.
fn repositories_below(worktree: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut found = Vec::new();
    let mut to_read = vec![worktree.to_path_buf()];
    while let Some(dir) = to_read.pop() {
        let (mut has_git, mut parts) = (false, 0);
        for (path, is_dir) in entries_in(&dir)? {
            let name = path.file_name().unwrap_or_default();
            if name == ".git" {
                has_git = true;
                continue;
            }
            parts += usize::from(PARTS.map(OsStr::new).contains(&name));
            if is_dir {
                to_read.push(path);
            }
        }
        if dir != worktree && (has_git || parts == PARTS.len()) {
            found.push(dir);
        }
    }
    Ok(found)
}
