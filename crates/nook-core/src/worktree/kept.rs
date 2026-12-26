//! Keeping everything of a worktree that goes although a commit in a submodule may be nowhere
//! else.
//!
//! Somebody can make such a commit while the teardown runs. What the teardown deleted cannot be
//! brought back, so the task is closed all the same, and nothing runs twice. But nothing of the
//! worktree is deleted: its directory is moved to a new one next to it, and the repositories of its
//! submodules follow. Only its `.git` goes. Nook never deletes what it kept, because only a person
//! can know whether they need it.
//!
//! The directory goes first and in one step, so whoever looks later finds either the worktree or
//! what was kept. If Nook is killed before the repositories follow, [`go_on`] moves them. Whenever
//! a task is closed, [`there`] names what is there, so nobody has to know at which step that was.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use super::clean::{canonical, not_removed};
use super::remove_listed;
use super::submodules::{ASIDE, Doubt, MODULES, git_in};
use crate::Error;
use crate::error::describe;
use crate::task_git::dir_of;

/// How the text about it begins.
pub(super) const KEPT: &str = "Nook kept everything of the worktree in ";

/// The file in what is kept that has this text.
const NOTE: &str = "nook-kept.txt";

/// Where something of one worktree is kept.
#[derive(Debug)]
struct Places {
    /// The directory of the worktree itself, next to where it was. The repositories of its
    /// submodules are in [`ASIDE`] in there.
    beside: PathBuf,
    /// The repositories, if they cannot be moved there. The repository of the project can be on
    /// another disk.
    in_repository: PathBuf,
}

impl Places {
    fn new(worktree: &Path, common_dir: &Path, number: u64) -> Self {
        let name = format!("{}{number}", prefix(worktree));
        Self {
            beside: worktree.with_file_name(&name),
            in_repository: common_dir.join(name),
        }
    }

    /// The numbers of those that are there. A person can have deleted some.
    fn numbers(worktree: &Path, common_dir: &Path) -> BTreeSet<u64> {
        let prefix = prefix(worktree);
        let dirs = [worktree.parent().unwrap_or(worktree), common_dir];
        let entries = dirs.into_iter().filter_map(|dir| fs::read_dir(dir).ok());
        let names = entries.flatten().flatten().map(|entry| entry.file_name());
        names
            .filter_map(|name| name.to_str()?.strip_prefix(&prefix)?.parse().ok())
            .collect()
    }

    /// Those of the two that are there.
    fn there(&self) -> Vec<&Path> {
        let mut both = vec![&*self.beside, &*self.in_repository];
        both.retain(|path| is_there(path));
        both
    }
}

/// How the names begin under which something of `worktree` is kept. A branch name cannot contain
/// `~`, so no worktree has such a name.
fn prefix(worktree: &Path) -> String {
    let name = worktree.file_name().unwrap_or_default();
    format!("{}~kept-", name.to_string_lossy())
}

/// Moves `worktree` away with everything that the `doubts` are about, and makes Git forget it.
/// Returns where it is, for the user. `dirs` are the Git directory of the worktree itself, and the
/// one that it shares with the others. The caller holds the
/// [`ProjectLock`](crate::lock::ProjectLock).
///
/// # Errors
///
/// Fails if something cannot be moved, or if Git does not forget the worktree. Nothing is deleted
/// then. If the directory was moved, the next call for the task finds it gone and [goes
/// on](go_on).
pub(super) fn keep(
    repo: &Path,
    worktree: &Path,
    dirs: (&Path, &Path),
    doubts: &[Doubt],
) -> Result<String, Error> {
    let last = Places::numbers(worktree, dirs.1).pop_last();
    let places = Places::new(worktree, dirs.1, last.map_or(1, |last| last + 1));
    let from = canonical(worktree);
    // The teardown can have deleted it.
    if is_there(worktree) {
        fs::rename(worktree, &places.beside).map_err(|error| {
            let why = format!(
                "{}, and it could not be moved to {}: {error}; the teardown has run already, and \
                 runs again the next time",
                doubts[0].why,
                places.beside.display()
            );
            not_removed(worktree, &why)
        })?;
    }
    finish(repo, worktree, dirs.0, &places, (from, doubts))
}

/// Goes on where [`keep`] was cut short after it had moved `worktree`. Returns `None` and does
/// nothing if it was not, so that somebody else has removed the directory.
pub(super) fn go_on(
    repo: &Path,
    worktree: &Path,
    dirs: (&Path, &Path),
    doubts: &[Doubt],
) -> Result<Option<String>, Error> {
    let last = Places::numbers(worktree, dirs.1).pop_last();
    let last = last.map(|number| Places::new(worktree, dirs.1, number));
    // It is the last that goes.
    let Some(places) = last.filter(|places| is_there(&places.beside.join(".git"))) else {
        return Ok(None);
    };
    let about = (canonical(worktree), doubts);
    finish(repo, worktree, dirs.0, &places, about).map(Some)
}

/// Moves the repositories to where the directory of the `worktree` is now, which had the canonical
/// path `from`, and makes Git forget the worktree.
fn finish(
    repo: &Path,
    worktree: &Path,
    git_dir: &Path,
    places: &Places,
    (from, doubts): (PathBuf, &[Doubt]),
) -> Result<String, Error> {
    let modules = git_dir.join(MODULES);
    let mut moved = vec![(from, places.beside.clone())];
    if is_there(&modules) {
        let from = canonical(&modules);
        let to = move_repositories(&modules, places).map_err(|error| {
            Error::failed(
                format!(
                    "{}, so the worktree {} goes to {}, but {} could not be moved after it",
                    doubts[0].why,
                    worktree.display(),
                    places.beside.display(),
                    modules.display()
                ),
                error,
            )
        })?;
        moved.push((from, to));
    }
    let whys: Vec<_> = doubts.iter().map(|doubt| why_now(doubt, &moved)).collect();
    let text = text(&listed([places]), &whys.join("; "));
    if let Some(place) = places.there().first() {
        // It is also in the answer, but only if Nook is not killed before that.
        let _ = write_new(&place.join(NOTE), &text);
    }
    // It only says where the Git directory was. If a retry makes the worktree again, it would lead
    // to that one, and Git in here would change it.
    let _ = fs::remove_file(places.beside.join(".git"));
    remove_listed(repo, &[], worktree, None)
        .map_err(|error| Error::other(format!("{}; {text}", describe(&error))))?;
    Ok(text)
}

/// Moves `modules` to one of the `places`, and returns to which.
fn move_repositories(modules: &Path, places: &Places) -> io::Result<PathBuf> {
    let inside = places.beside.join(ASIDE);
    if fs::rename(modules, &inside).is_ok() {
        return Ok(inside);
    }
    fs::rename(modules, &places.in_repository)?;
    Ok(places.in_repository.clone())
}

/// What `doubt` is about, and how to get at it, once each first path in `moved` is at the second.
fn why_now(doubt: &Doubt, moved: &[(PathBuf, PathBuf)]) -> String {
    let Some((repository, commit)) = &doubt.commit else {
        return doubt.why.clone();
    };
    let now = moved.iter().find_map(|(from, to)| {
        let rest = repository.strip_prefix(from).ok()?;
        Some(to.join(rest))
    });
    let now = now.unwrap_or_else(|| repository.clone());
    // The text has the path if the files of the submodule are gone.
    let why = { &doubt.why }.replace(&*repository.to_string_lossy(), &now.to_string_lossy());
    let git = git_in(&now);
    format!("{why}; to push it, run {git} push <remote> {commit}:refs/heads/<branch>")
}

/// Writes `text` to `path` if nothing is there, also no link, because that is of somebody else.
fn write_new(path: &Path, text: &str) -> io::Result<()> {
    let mut file = fs::File::create_new(path)?;
    writeln!(file, "{text}")
}

/// What is kept of `worktree`, for the user, also from an earlier time. `None` if there is nothing.
pub(super) fn there(repo: &Path, worktree: &Path) -> Option<String> {
    let common_dir = dir_of(repo, "--git-common-dir").ok()?;
    let numbers = Places::numbers(worktree, &common_dir).into_iter();
    let used: Vec<_> = numbers
        .map(|number| Places::new(worktree, &common_dir, number))
        .collect();
    let why = format!("a commit in a submodule may be nowhere else, see {NOTE} in there");
    (!used.is_empty()).then(|| text(&listed(&used), &why))
}

fn text(places: &str, why: &str) -> String {
    format!("{KEPT}{places}, because {why}; delete that yourself once you need nothing in it")
}

/// The directories of `all` that are there.
fn listed<'a>(all: impl IntoIterator<Item = &'a Places>) -> String {
    let there = all.into_iter().flat_map(Places::there);
    let there: Vec<_> = there.map(|path| path.display().to_string()).collect();
    there.join(" and ")
}

/// Whether anything is at `path`, also a link that leads nowhere.
fn is_there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

#[cfg(test)]
mod tests;
