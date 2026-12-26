//! Whether the commits in the submodules of a worktree can be found again once it is gone.
//!
//! The repository of a submodule is in the Git directory of the worktree, or in the submodule
//! itself, and goes with the worktree. So each commit in it that has a name must be somewhere
//! else: on a remote, as far as a remote-tracking branch says, or in a submodule of the repository
//! itself. A name is a branch, a tag, a stash or any other ref, what is checked out, and each
//! entry of a reflog. If nobody can tell, the worktree stays.
//!
//! An agent can write the settings of a submodule, and they can name programs. The commands here
//! only read refs, commits, and the index, for which Git runs none, and they fetch nothing.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use super::clean::{canonical, not_removed};
use super::remove_listed;
use super::rest::Keeper;
use crate::Error;
use crate::error::describe;
use crate::git::{Git, PROTOCOLS, git};
use crate::task_git::{TaskGit, dir_of, file_error, read_if_exists};

/// Where the repositories of submodules are in the Git directory of a worktree.
const MODULES: &str = "modules";

/// Fails if removing the worktree of `git` could lose a commit in a submodule, or something that
/// is staged in one that is no longer in its place. `submodules` are the paths of those that are
/// filled in, also in other submodules. Nothing in the directory of Nook, that of `keeper`, counts
/// as somewhere else, because Nook deletes the temporary files and the worktrees there.
pub(super) fn check(
    git: &TaskGit,
    submodules: &[PathBuf],
    keeper: Option<Keeper<'_>>,
) -> Result<(), Error> {
    let (git_dir, common_dir) = (git.git_dir(), git.common_dir());
    check_in(git.worktree(), git_dir, common_dir, submodules, keeper)
}

/// Makes Git forget `worktree`, whose directory is gone, if its Git directory has nothing that
/// would be lost. The caller holds the [`ProjectLock`](crate::lock::ProjectLock). Returns what
/// could not be deleted, see [`rest::delete`](super::rest::delete).
pub(super) fn remove_gone(
    repo: &Path,
    worktree: &Path,
    keeper: Option<Keeper<'_>>,
) -> Result<Option<String>, Error> {
    let remove = || remove_listed(repo, &[], worktree, keeper);
    let common_dir = dir_of(repo, "--git-common-dir")?;
    let pointer = canonical(worktree).join(".git");
    for git_dir in dirs_in(&common_dir.join("worktrees"))? {
        // Git does not know a worktree without this file either.
        let Ok(Some(written)) = read_if_exists(&git_dir.join("gitdir")) else {
            continue;
        };
        let written = git_dir.join(OsStr::from_bytes(written.trim_ascii_end()));
        if canonical(&written) == pointer {
            check_in(worktree, &git_dir, &common_dir, &[], keeper)?;
            return without_modules(&git_dir, remove);
        }
    }
    remove()
}

/// Lets `remove` delete the Git directory `git_dir` of a worktree, with the repositories of its
/// submodules under another name. Git deletes one file after the other. If it is cut short, a
/// repository with only a part of its files would keep the worktree for ever, because nobody could
/// tell what was in it. If `remove` fails, they get their name back.
pub(super) fn without_modules<T>(
    git_dir: &Path,
    remove: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    let modules = git_dir.join(MODULES);
    let aside = git_dir.join("nook-modules");
    // Usually there are none.
    let _ = fs::rename(&modules, &aside);
    remove().inspect_err(|_| {
        let _ = fs::rename(&aside, &modules);
    })
}

fn check_in(
    worktree: &Path,
    git_dir: &Path,
    common_dir: &Path,
    submodules: &[PathBuf],
    keeper: Option<Keeper<'_>>,
) -> Result<(), Error> {
    let git_dir = canonical(git_dir);
    let mut inner = repositories_in(&git_dir.join(MODULES))?;
    let mut going = vec![canonical(worktree), git_dir];
    going.extend(keeper.map(|keeper| canonical(keeper.nook.root())));
    let cannot_tell = |name: &str, error: &Error| {
        let error = describe(error);
        not_removed(
            worktree,
            &format!("nobody can tell whether everything in {name} is somewhere else too: {error}"),
        )
    };

    let mut repositories = BTreeMap::new();
    for path in submodules {
        let dir = worktree.join(path);
        let pointer = fs::symlink_metadata(dir.join(".git"));
        // The teardown can have deleted it.
        if pointer.is_err_and(|error| error.kind() == ErrorKind::NotFound) {
            continue;
        }
        let name = format!("the submodule {}", path.display());
        // Git would take the repository around it if this did not name it.
        let own = ["--git-dir=.git", "rev-parse", "--absolute-git-dir"];
        let own = git(&dir, own).env(PROTOCOLS, "").path();
        let own = canonical(&own.map_err(|error| cannot_tell(&name, &error))?);
        inner.extend(repositories_in(&own.join(MODULES))?);
        repositories.insert(own, name);
    }
    for own in inner {
        let name = format!("the repository {} of a submodule", own.display());
        repositories.entry(own).or_insert(name);
    }

    let mut lost = Vec::new();
    for (repository, name) in repositories {
        let commits = without_a_remote(&repository, &going);
        let commits = commits.map_err(|error| cannot_tell(&name, &error))?;
        if !commits.is_empty() {
            lost.push((name, commits));
        }
    }
    let mut others = repositories_in(&common_dir.join(MODULES))?.into_iter();
    loop {
        let Some((name, commits)) = lost.first() else {
            return Ok(());
        };
        let Some(other) = others.next() else {
            return Err(not_removed(worktree, &only_there(name, commits)));
        };
        let has = commits_of(&other, &going);
        for (_, commits) in &mut lost {
            commits.retain(|commit| !has.contains(commit));
        }
        lost.retain(|(_, commits)| !commits.is_empty());
    }
}

/// Why a worktree stays that has the `commits` in the submodule `name`, the newest first.
fn only_there(name: &str, commits: &[String]) -> String {
    let more = match commits.len() {
        1 => String::new(),
        count => format!(" and {} more", count - 1),
    };
    format!(
        "{name} has the commit {}{more}, and Nook knows of no remote and no submodule of the \
         repository that has it too; push it, or if you do not need it, remove the worktree with \
         git worktree remove --force, without the teardown",
        commits[0]
    )
}

/// The commits in `repository` that have a name there and that no remote is known to have, the
/// newest first. A remote in one of the directories `going` does not count.
///
/// # Errors
///
/// Fails if git fails, and if this is not all that could be lost.
fn without_a_remote(repository: &Path, going: &[PathBuf]) -> Result<Vec<String>, Error> {
    let git = |args: &[&str]| git_of(repository, args);
    if !git(&["reflog", "exists", "HEAD"]).succeeds()? {
        return Err(Error::other(
            "it has no reflog, so nothing names a commit that is no longer checked out",
        ));
    }
    if !dirs_in(&repository.join("worktrees"))?.is_empty() {
        return Err(Error::other(
            "it has worktrees of its own; remove them with git worktree remove, or git worktree \
             prune if they are gone",
        ));
    }
    // Without an index, nothing was ever checked out or staged.
    let staged = ["diff-index", "--cached", "--quiet", "--no-ext-diff"];
    let staged = git(&staged).args(["--ignore-submodules=dirty", "HEAD"]);
    if repository.join("index").exists() && !staged.succeeds()? {
        return Err(Error::other("it has staged changes that are not committed"));
    }

    let mut known = Vec::new();
    for remote in git(&["remote"]).text()?.lines() {
        // One without an address has nothing.
        let are_elsewhere = |options: &[&str]| {
            let urls = git(&["remote", "get-url", "--all"]).args(options);
            let urls = urls.args([remote]).text();
            urls.is_ok_and(|urls| urls.lines().all(|url| is_elsewhere(url, going)))
        };
        // A push can go to another address, and also moves the remote-tracking branch.
        if are_elsewhere(&[]) && are_elsewhere(&["--push"]) {
            known.push(format!("--glob=refs/remotes/{remote}/*"));
        }
    }
    let commits = git(&["rev-list", "--all", "--reflog", "--not"]).args(known);
    Ok(commits.text()?.lines().map(str::to_owned).collect())
}

/// Whether the remote at `url` stays if the directories `going` go. One on this machine has to be
/// there now.
fn is_elsewhere(url: &str, going: &[PathBuf]) -> bool {
    let path = url.strip_prefix("file://").unwrap_or(url);
    // Git takes what is before a colon for a host, or for a protocol, unless it has a slash.
    let host = path.split_once(':').map(|(host, _)| host);
    if host.is_some_and(|host| !host.contains('/')) {
        return true;
    }
    let place = Path::new(path);
    let own = place.join(".git");
    let repository = if own.is_dir() { &own } else { place };
    // Nobody can tell from where a relative one was meant.
    place.is_absolute() && is_whole_without(repository, going)
}

/// Whether `repository` still has all its objects if the directories `going` go. It can borrow
/// some from another one, as after `git clone --shared`.
fn is_whole_without(repository: &Path, going: &[PathBuf]) -> bool {
    let Ok(counted) = git_of(repository, &["count-objects", "--verbose"]).text() else {
        return false;
    };
    let borrowed = counted
        .lines()
        .filter_map(|line| line.strip_prefix("alternate: "));
    let own = repository.join("objects");
    borrowed.map(PathBuf::from).chain([own]).all(|objects| {
        let place = objects.canonicalize();
        place.is_ok_and(|place| !going.iter().any(|dir| place.starts_with(dir)))
    })
}

/// The commits that `repository` still has if the directories `going` go, and that its refs, and
/// what is checked out there, lead to. What is checked out in another worktree of it does not
/// count, because that can be the one that goes. None if nobody can tell.
fn commits_of(repository: &Path, going: &[PathBuf]) -> HashSet<String> {
    if !is_whole_without(repository, going) {
        return HashSet::new();
    }
    let commits = git_of(repository, &["rev-list", "--single-worktree", "--all"]).text();
    commits
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Git with `args` in the repository of a submodule, whose files may be gone. It fetches nothing.
fn git_of(repository: &Path, args: &[&str]) -> Git {
    git(repository, args)
        .env("GIT_DIR", repository)
        .env("GIT_WORK_TREE", repository)
        .env(PROTOCOLS, "")
}

/// The repositories of submodules below `modules`, also those of submodules in them. The name of
/// a submodule can have slashes, so they are not all directly in it.
fn repositories_in(modules: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut found = Vec::new();
    for dir in dirs_in(modules)? {
        // Without its objects, nothing is left of a repository.
        if fs::symlink_metadata(dir.join("objects")).is_ok() {
            found.extend(repositories_in(&dir.join(MODULES))?);
            found.push(dir);
        } else {
            found.extend(repositories_in(&dir)?);
        }
    }
    Ok(found)
}

/// The directories in `dir`, without links. None if there is no `dir`.
fn dirs_in(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let failed = |error| file_error(dir, &error);
    let entries = match fs::read_dir(dir) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.map_err(failed)?,
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(failed)?;
        if entry.file_type().map_err(failed)?.is_dir() {
            dirs.push(entry.path());
        }
    }
    Ok(dirs)
}

#[cfg(test)]
mod tests;
