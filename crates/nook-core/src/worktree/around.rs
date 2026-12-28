//! Finding the worktree that a folder is in, also if Git cannot use that worktree.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::thread::sleep;

use super::canonical;
use crate::Error;
use crate::git::git;
use crate::paths::{NookDir, is_there};
use crate::project::{Found, look_for_repository};

mod list;

use list::{Change, POLL, list_between_changes};

/// The root of the worktree around `folder`, if it is one of the repository that `dir` is in.
///
/// A worktree is one of the repository if its `.git` leads there. Git is not asked about
/// `folder`, because it fails in the same way in a folder that has nothing to do with the
/// repository. So it does not matter who owns the worktree, or whether it was moved.
/// `None` also if `dir` is in no repository.
///
/// The caller does not hold the lock of the project of `nook` that the repository can be. If Git
/// fails, this waits about a second, because a worktree can be half made or half removed.
///
/// # Errors
///
/// Fails if Git fails in `dir`, if a `.git` there is a link to something that is gone, and if the
/// repository lists a worktree around `folder` whose `.git` leads to no repository. It can be
/// broken, or another folder can be in its place. The error is [`Error::WorktreesChange`] if Nook
/// can be the reason that a worktree is not whole, and if `folder` is gone.
pub fn worktree_around(
    nook: &NookDir,
    dir: &Path,
    folder: &Path,
) -> Result<Option<PathBuf>, Error> {
    find(nook, dir, folder, || sleep(POLL))
}

/// Does what [`worktree_around`] says, and calls `pause` each time before it asks Git again.
fn find(
    nook: &NookDir,
    dir: &Path,
    folder: &Path,
    pause: impl FnMut(),
) -> Result<Option<PathBuf>, Error> {
    let repository = match look_for_repository(dir)? {
        Found::Repository(git_dir) => git_dir,
        Found::Bare(git_dir) => canonical(&git_dir),
        Found::Nothing => return without_repository(dir),
    };
    // Before 2.46, Git in a linked worktree does not say that the repository is bare if that is
    // in its `config.worktree`, as after `git sparse-checkout set`. So it is named here.
    let list = || {
        let git = git(dir, [OsStr::new("--git-dir"), repository.as_os_str()]);
        git.args(["worktree", "list", "--porcelain", "-z"]).bytes()
    };
    let look = || Change::look(nook, &repository);
    // Looked at before and after the wait. A worktree that is removed meanwhile has no `.git` after
    // it, and one that Nook puts back has none before it, and `folder` would seem to be outside.
    let folder = canonical(folder);
    let roots = folder.ancestors().map(|root| (root, git_dir_of(root)));
    let roots: Vec<_> = roots.collect();
    let list = list_between_changes(list, look, pause)?;
    // If it was in a worktree that has lost its `.git` before this looked, nobody can tell now.
    if !is_there(&folder)? {
        let gone = Error::other(format!("{} is gone", folder.display()));
        return Err(Error::WorktreesChange {
            source: Box::new(gone),
        });
    }
    let fields = || list.split(|&byte| byte == 0);
    // Git lists the repository itself first, which is no worktree if it is bare.
    let is_bare = fields().any(|field| field == b"bare");
    let listed = fields().filter_map(|field| field.strip_prefix(b"worktree "));
    let listed = listed.map(|path| canonical(Path::new(OsStr::from_bytes(path))));
    let listed: Vec<_> = listed.skip(usize::from(is_bare)).collect();
    let linked = repository.join("worktrees");
    for (root, git_dir) in roots {
        let git_dir = git_dir.or_else(|| git_dir_of(root));
        let git_dir = git_dir.as_deref();
        let is_main = !is_bare && git_dir == Some(&*repository);
        if is_main || git_dir.and_then(Path::parent) == Some(&*linked) {
            return Ok(Some(root.to_owned()));
        }
        // Another repository can be where a worktree was.
        let is_another = || git_dir.map_or(Ok(false), |git_dir| is_there(&git_dir.join("HEAD")));
        if listed.iter().any(|listed| listed == root) && !is_another()? {
            let error = Error::other(format!(
                "Git lists {} as a worktree, but the `.git` there leads to no repository; run \
                 `git worktree repair` if it is one, or `git worktree prune` if it is not anymore",
                root.display()
            ));
            // Git deletes the files of a worktree first, and forgets it after that. It never
            // changes where a `.git` leads meanwhile.
            return Err(match git_dir {
                None => look().explain(error),
                Some(_) => error,
            });
        }
    }
    Ok(None)
}

/// The answer for a `dir` in which Git finds no repository. It passes over a link that leads
/// nowhere, for example while its disk is away.
fn without_repository(dir: &Path) -> Result<Option<PathBuf>, Error> {
    let mut links = dir.ancestors().map(|dir| dir.join(".git"));
    // Git cannot follow one that cannot be looked up either.
    match links.find(|link| link.is_symlink() && !link.try_exists().unwrap_or(false)) {
        Some(link) => Err(Error::other(format!(
            "{} is a link to something that is not there",
            link.display()
        ))),
        None => Ok(None),
    }
}

/// Where the `.git` in `root` leads, also if nothing is there.
fn git_dir_of(root: &Path) -> Option<PathBuf> {
    let link = root.join(".git");
    if link.is_dir() {
        return Some(canonical(&link));
    }
    let text = fs::read(link).ok()?;
    let path = text.strip_prefix(b"gitdir: ")?.trim_ascii_end();
    Some(canonical(&root.join(OsStr::from_bytes(path))))
}

#[cfg(test)]
mod tests;
