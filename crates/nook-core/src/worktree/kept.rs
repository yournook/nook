//! Keeping everything of a worktree that goes although a commit in a submodule may be nowhere
//! else.
//!
//! Somebody can make such a commit while the teardown runs. What the teardown deleted cannot be
//! brought back, so the task is closed all the same, and nothing runs twice. But nothing of the
//! worktree is deleted: its directory is moved to a new one, and the repositories of its submodules
//! follow. Nook never deletes what it kept, because only a person can know whether they need it.
//!
//! A retry makes a new worktree where the old one was. So what is kept is [settled](settled) first:
//! nothing in it leads there.
//!
//! The directory goes in one step, so whoever looks later finds either the worktree or what was
//! kept. Before that, Nook [notes](Unfinished) in the Git directory of the worktree what it does.
//! That directory is the last that goes. So if Nook is killed, [`go_on`] finds the note and does
//! the rest. Whenever a task is closed, [`there`] names what is there.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::clean::{canonical, not_removed};
use super::remove_listed;
use super::submodules::{ASIDE, About, Doubt, MODULES, git_in};
use crate::Error;
use crate::error::describe;
use crate::private;
use crate::task_git::{dir_of, read_if_exists};

mod settled;

/// How the text about it begins.
pub(super) const KEPT: &str = "Nook kept everything of the worktree in ";

/// The file in what is kept that has this text.
const NOTE: &str = "nook-kept.txt";

/// The file in the Git directory of a worktree that has what is [`Unfinished`].
const UNFINISHED: &str = "nook-keeps.json";

/// Where something of one worktree is kept. The name of the worktree is a directory of its own in
/// there, because with anything more in it, it could be longer than a file system allows.
#[derive(Debug)]
struct Places {
    /// The directory of the worktree itself, on the same disk as before. The repositories of its
    /// submodules are in [`ASIDE`] in there. No branch begins with a dot, so no worktree is there.
    beside: PathBuf,
    /// The repositories, if they cannot be moved there. The repository of the project can be on
    /// another disk.
    in_repository: PathBuf,
}

impl Places {
    fn new(worktree: &Path, common_dir: &Path, number: u64) -> Self {
        let [beside, in_repository] = Self::dirs(worktree, common_dir);
        Self {
            beside: beside.join(number.to_string()),
            in_repository: in_repository.join(number.to_string()),
        }
    }

    /// The directories that have both, for each time that `worktree` was kept.
    fn dirs(worktree: &Path, common_dir: &Path) -> [PathBuf; 2] {
        let name = worktree.file_name().unwrap_or_default();
        [
            worktree.with_file_name(".nook-kept").join(name),
            common_dir.join("nook-kept").join(name),
        ]
    }

    /// The numbers of those that are there. A person can have deleted some.
    fn numbers(worktree: &Path, common_dir: &Path) -> BTreeSet<u64> {
        let dirs = Self::dirs(worktree, common_dir).into_iter();
        let entries = dirs.filter_map(|dir| fs::read_dir(dir).ok());
        let names = entries.flatten().flatten().map(|entry| entry.file_name());
        names
            .filter_map(|name| name.to_str()?.parse().ok())
            .collect()
    }

    /// Those of the two that are there.
    fn there(&self) -> Vec<&Path> {
        let mut both = vec![&*self.beside, &*self.in_repository];
        both.retain(|path| is_there(path));
        both
    }
}

/// What tells one directory from every other one on its disk, also after it was moved. The time is
/// that when it was made, if the file system knows it, because some use the number again after a
/// deletion. The number of the disk is not in it, because that can be another one after a restart.
type Identity = (u64, Option<SystemTime>);

fn identity(dir: &Path) -> Option<Identity> {
    let found = fs::symlink_metadata(dir).ok()?;
    Some((found.ino(), found.created().ok()))
}

/// What Nook does with a worktree until Git has forgotten it.
#[derive(Debug, Serialize, Deserialize)]
struct Unfinished {
    number: u64,
    /// Which directory is moved. `None` if the teardown deleted it.
    dir: Option<Identity>,
    /// Why. Once the repositories are moved, nobody can find that out again.
    doubts: Vec<Doubt>,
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
    doubts: Vec<Doubt>,
) -> Result<String, Error> {
    let last = Places::numbers(worktree, dirs.1).pop_last();
    let unfinished = Unfinished {
        number: last.map_or(1, |last| last.saturating_add(1)),
        dir: identity(worktree),
        doubts,
    };
    let places = Places::new(worktree, dirs.1, unfinished.number);
    let note = dirs.0.join(UNFINISHED);
    let move_away = || {
        private::replace(&note, &serde_json::to_vec(&unfinished)?)?;
        if unfinished.dir.is_none() {
            return Ok(());
        }
        private::create_parent(&places.beside)?;
        fs::rename(worktree, &places.beside)
    };
    move_away().map_err(|error| {
        let _ = fs::remove_file(&note);
        let why = format!(
            "{}, and it could not be moved to {}: {error}; the teardown has run already, and runs \
             again the next time; if you drop the task then, what the teardown changed is \
             committed to the branch with everything else, so look at git status in the worktree \
             first",
            unfinished.doubts[0].why,
            places.beside.display()
        );
        not_removed(worktree, &why)
    })?;
    finish(repo, worktree, dirs, &unfinished)
}

/// Goes on where [`keep`] was cut short after it had moved `worktree`, which is gone. Returns
/// `None` and does nothing if it was not, so that somebody else has removed the directory.
pub(super) fn go_on(
    repo: &Path,
    worktree: &Path,
    dirs: (&Path, &Path),
) -> Result<Option<String>, Error> {
    let content = read_if_exists(&dirs.0.join(UNFINISHED))?.unwrap_or_default();
    let Ok(unfinished) = serde_json::from_slice::<Unfinished>(&content) else {
        return Ok(None);
    };
    let places = Places::new(worktree, dirs.1, unfinished.number);
    // A person can have put another one there.
    if unfinished.dir.is_some() && identity(&places.beside) != unfinished.dir {
        return Ok(None);
    }
    finish(repo, worktree, dirs, &unfinished).map(Some)
}

/// Does what is left once the directory of `worktree` is moved, also if a part of that is done.
fn finish(
    repo: &Path,
    worktree: &Path,
    (git_dir, common_dir): (&Path, &Path),
    Unfinished { number, doubts, .. }: &Unfinished,
) -> Result<String, Error> {
    let places = &Places::new(worktree, common_dir, *number);
    let git_dir = &canonical(git_dir);
    let modules = git_dir.join(MODULES);
    if is_there(&modules) {
        move_repositories(&modules, places).map_err(|error| {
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
    }
    let repositories = if is_there(&places.in_repository) {
        places.in_repository.clone()
    } else {
        places.beside.join(ASIDE)
    };
    let moved = settled::Moved {
        git_dir,
        files: (canonical(worktree), places.beside.clone()),
        modules: (modules, repositories),
    };
    if places.there().is_empty() {
        // The teardown deleted the rest, and the repository of the submodule is somewhere else.
        let _ = private::create_dir(&places.beside);
    }
    moved.settle(&places.beside.join(NOTE));
    let whys: Vec<_> = doubts.iter().map(|doubt| why_now(doubt, &moved)).collect();
    let text = text(&listed([places]), &whys.join("; "));
    if let Some(place) = places.there().first() {
        // It is also in the answer, but only if Nook is not killed before that.
        let _ = write_new(&place.join(NOTE), &text);
    }
    remove_listed(repo, &[], worktree, None)
        .map_err(|error| Error::other(format!("{}; {text}", describe(&error))))?;
    Ok(text)
}

/// Moves `modules` to one of the `places`.
fn move_repositories(modules: &Path, places: &Places) -> io::Result<()> {
    if fs::rename(modules, places.beside.join(ASIDE)).is_ok() {
        return Ok(());
    }
    private::create_parent(&places.in_repository)?;
    fs::rename(modules, &places.in_repository)
}

/// What `doubt` is about, and how to get at it, once everything is where `moved` says.
fn why_now(Doubt { why, about }: &Doubt, moved: &settled::Moved<'_>) -> String {
    let now = |path: &Path| moved.now(path).unwrap_or_else(|| path.to_path_buf());
    // The text has the path if the files of the submodule are gone.
    let with_place = |text: &str, path: &Path| {
        text.replace(&*path.to_string_lossy(), &now(path).to_string_lossy())
    };
    match about {
        About::Unknown => why.clone(),
        About::Commit { repository, commit } => {
            let why = with_place(why, repository);
            let git = git_in(&now(repository));
            format!("{why}; to push it, run {git} push <remote> {commit}:refs/heads/<branch>")
        }
        About::Borrowed {
            repository,
            objects,
            ..
        } => {
            let why = with_place(&with_place(why, objects), repository);
            let end = if moved.now(objects).is_some() {
                "which Nook kept, too"
            } else {
                "which Nook does not keep, so once that is gone, what only it has is missing"
            };
            format!("{why}, {end}")
        }
    }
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
