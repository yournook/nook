//! Finding out whether tracked files changed while a setup ran again.
//!
//! A setup that runs again works in a worktree with a commit to check. What it changed there and
//! did not finish would be taken for a change of the task: a recheck would refuse the worktree,
//! and a retry would commit it as the work of the agent. Nook changes nothing itself, because it
//! cannot know whether the setup or a person made a change.
//!
//! An agent has worked in the worktree, so Git must not run there with settings that the agent
//! can write unnoticed: they can name programs. [`TaskGit`] knows the repository of the worktree
//! from before the setup, and uses only the objects of a submodule.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::task::spawn_blocking;

use crate::Error;
use crate::repository::git::listed;
use crate::repository::prepared::file_hash;
use crate::repository::task_git::{TaskGit, gitlinks};
use crate::system::error::describe;

/// How many files an error names.
const MAX_NAMED: usize = 10;

/// What stands for the commit that is checked out among the paths. A person can read it, and no
/// file is likely to have this name.
const HEAD: &str = "HEAD (the commit that is checked out)";

/// The commit of a worktree, and the tracked files that differ from it, also those in its
/// submodules.
#[derive(Debug, Default)]
pub(super) struct Tracked {
    files: BTreeMap<PathBuf, State>,
    /// The submodules whose files could not be compared.
    unknown: BTreeSet<PathBuf>,
}

/// How a file differs from the commit.
#[derive(Debug, PartialEq, Eq)]
struct State {
    /// What Git says about it: its modes, and its content in the commit and in the index. Empty
    /// for a file in a submodule.
    record: Vec<u8>,
    /// What is on the disk, of which Git says only that it differs. For a submodule, the commit
    /// that is checked out in there.
    content: Option<String>,
    link: Option<PathBuf>,
    /// The permission of its owner to run it, the only one that Git knows.
    executable: Option<u32>,
}

impl State {
    fn of(path: &Path, record: &[u8]) -> Self {
        let mode = fs::symlink_metadata(path).map(|found| found.permissions().mode());
        Self {
            record: record.to_vec(),
            content: file_hash(path),
            link: fs::read_link(path).ok(),
            executable: mode.ok().map(|mode| mode & 0o100),
        }
    }
}

impl Tracked {
    pub(super) async fn look(git: &Arc<TaskGit>) -> Result<Self, Error> {
        let git = Arc::clone(git);
        spawn_blocking(move || Self::read(&git))
            .await
            .expect("comparing the tracked files does not panic")
    }

    fn read(git: &TaskGit) -> Result<Self, Error> {
        let args = [
            "status",
            "--porcelain=v2",
            "--branch",
            "--no-ahead-behind",
            "-z",
            "--untracked-files=no",
            // Compared below. Git would run in them with their settings.
            "--ignore-submodules=dirty",
            "--no-renames",
        ];
        let mut tracked = Self::default();
        let status = git.git_with_its_index(&args).attributes_from("HEAD");
        for record in status.bytes()?.split(|&byte| byte == 0) {
            if let Some(path) = path_in(record) {
                let state = State::of(&git.worktree().join(path), record);
                tracked.files.insert(path.to_path_buf(), state);
            }
        }
        let entries = ["ls-files", "--stage", "-z"];
        let entries = git.git_with_its_index(&entries).text()?;
        for (path, commit) in gitlinks(&entries) {
            tracked.add_submodule(git, Path::new(path), commit)?;
        }
        Ok(tracked)
    }

    /// Adds the submodule at `path` if another commit than `commit` is checked out in there, and
    /// its files that differ from `commit`, also those in its own submodules. One that cannot
    /// be compared is no error, because the setup has to run all the same.
    fn add_submodule(&mut self, git: &TaskGit, path: &Path, commit: &str) -> Result<(), Error> {
        let dir = git.worktree().join(path);
        // It is not filled in, and Git would look at the repository around it.
        if fs::symlink_metadata(dir.join(".git")).is_err() {
            if fs::read_dir(&dir).is_ok_and(|mut entries| entries.next().is_some()) {
                self.unknown.insert(path.to_path_buf());
            }
            return Ok(());
        }
        let found = git.checked_out_in(path).and_then(|head| {
            if let Some(head) = head.filter(|head| head != commit) {
                let state = self.files.entry(path.to_path_buf());
                state.or_insert_with(|| State::of(&dir, b"")).content = Some(head);
            }
            git.look_into_submodule(path, commit)
        });
        let found = match found {
            Ok(found) => found,
            Err(error) => {
                let error = describe(&error);
                tracing::warn!(submodule = %dir.display(), error, "could not compare it");
                self.unknown.insert(path.to_path_buf());
                return Ok(());
            }
        };
        for file in found.modified {
            let state = State::of(&dir.join(&file), b"");
            self.files.insert(path.join(&file), state);
        }
        for (nested, commit) in gitlinks(&found.entries) {
            self.add_submodule(git, &path.join(nested), commit)?;
        }
        Ok(())
    }

    /// The paths of what is not the same in `later`, without the files of a submodule that could
    /// be compared only once: what differs there can be a change from before the setup.
    pub(super) fn changed_until(&self, later: &Self) -> Vec<PathBuf> {
        let paths: BTreeSet<&PathBuf> = self.files.keys().chain(later.files.keys()).collect();
        let is_known = |path: &Path| {
            let mut above = path.ancestors().skip(1);
            !above.any(|dir| self.unknown.contains(dir) || later.unknown.contains(dir))
        };
        let changed = paths.into_iter().filter(|path| is_known(path));
        let changed = changed.filter(|path| self.files.get(*path) != later.files.get(*path));
        changed.cloned().collect()
    }
}

/// The path in a `record` of `git status --porcelain=v2`. `None` for a line that is about no file
/// and no commit.
fn path_in(record: &[u8]) -> Option<&Path> {
    if record.starts_with(b"# branch.oid ") {
        return Some(Path::new(HEAD));
    }
    let count = match record.first()? {
        b'1' => 9,
        // It has a conflict.
        b'u' => 11,
        _ => return None,
    };
    let fields = record.splitn(count, |&byte| byte == b' ');
    fields.last().map(|path| Path::new(OsStr::from_bytes(path)))
}

/// The first of `paths`, for an error, and how many there are besides.
pub(super) fn named(paths: &[PathBuf]) -> String {
    let first = paths.iter().take(MAX_NAMED);
    let first: Vec<_> = first.map(|path| path.to_string_lossy()).collect();
    let mut named = listed(&first).replace('\n', ", ");
    if paths.len() > MAX_NAMED {
        let _ = write!(named, ", and {} more", paths.len() - MAX_NAMED);
    }
    named
}

#[cfg(test)]
mod tests;
