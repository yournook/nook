//! Making what is kept of a worktree stand on its own.
//!
//! A retry makes a new worktree at the same path, and Git gives it a Git directory with the same
//! name. The files of a submodule and its repository name each other by such paths, so Git in what
//! is kept would change the work of the next agent. Here each of these paths gets the place that is
//! right now. Then Git works in each kept submodule. Where that cannot be done, a `.git` only says
//! where the text about it is. Git calls that an invalid format and names the file. The one of the
//! worktree itself is always so. Without it, Git would look for a repository in the directories
//! above.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Component, Path, PathBuf};

use rustix::fs::CWD;

use crate::delete::make_writable;
use crate::private;
use crate::task_git::read_if_exists;
use crate::worktree::clean::canonical;
use crate::worktree::submodules::{ALTERNATES, MODULES, git_of, repositories_in};

/// How a `.git` begins that leads to a repository.
const LEADS: &[u8] = b"gitdir: ";

/// How one begins in what is kept without a repository.
const WITHOUT: &[u8] = b"Nook kept this, and Git has no repository for it here. See ";

/// What was moved. Each path is with where that is now, and the first is canonical.
#[derive(Debug)]
pub(super) struct Moved<'a> {
    /// The canonical Git directory of the worktree, which goes.
    pub(super) git_dir: &'a Path,
    /// The directory of the worktree.
    pub(super) files: (PathBuf, PathBuf),
    /// The repositories of its submodules.
    pub(super) modules: (PathBuf, PathBuf),
}

impl Moved<'_> {
    /// Where the canonical `path` is now, or `None` if it was not moved.
    pub(super) fn now(&self, path: &Path) -> Option<PathBuf> {
        let places = [&self.files, &self.modules];
        let mut places = places.into_iter();
        places.find_map(|(old, new)| Some(new.join(path.strip_prefix(old).ok()?)))
    }

    /// Settles everything that was moved, also if a part of it is settled already. `note` is where
    /// the text about it will be. This does not fail, because what cannot be settled names that.
    pub(super) fn settle(&self, note: &Path) {
        let (old_files, files) = &self.files;
        // What is behind a link was not moved. It is of somebody else.
        let (repositories, pointers): (Vec<_>, Vec<_>) =
            found_in(files).into_iter().partition(|git| is_dir(git));
        let old_of = |git: &Path| old_files.join(git.strip_prefix(files).unwrap_or(git));

        // A `.git` leads only to a repository that is settled.
        self.settle_repositories(&self.modules.0, &self.modules.1);
        for git in &repositories {
            self.settle_repository(&old_of(git), git);
            self.settle_repositories(&old_of(git).join(MODULES), &git.join(MODULES));
        }
        for git in &pointers {
            self.settle_pointer(&old_of(git), git, note);
        }
        if is_dir(files) {
            write(&files.join(".git"), WITHOUT, note);
        }
    }

    /// Settles the repositories in the directory `new`, which was at `old`.
    fn settle_repositories(&self, old: &Path, new: &Path) {
        if !is_dir(new) {
            return;
        }
        for repository in repositories_in(new).unwrap_or_default() {
            let old = old.join(repository.strip_prefix(new).unwrap_or(&repository));
            self.settle_repository(&old, &repository);
        }
    }

    /// Settles the `repository` that was at `old`. It names the directory of its files, and
    /// without that, Git takes the one with the `.git` that leads to it.
    fn settle_repository(&self, old: &Path, repository: &Path) {
        for name in ["config", "config.worktree"] {
            let file = repository.join(name);
            // Git would change what a link leads to.
            if fs::symlink_metadata(&file).is_ok_and(|file| file.is_file()) {
                let config = git_of(repository, &["config", "--file"]).args([&file]);
                // Usually only one of the two has it.
                let _ = config.args(["--unset-all", "core.worktree"]).run();
            }
        }
        let objects = repository.join("objects");
        let file = objects.join(ALTERNATES);
        if is_dir(&objects)
            && is_dir(&objects.join("info"))
            && let Ok(Some(lines)) = read_if_exists(&file)
        {
            let objects = old.join("objects");
            let lines = lines.split(|&byte| byte == b'\n').map(|line| {
                // Not a path, or one that Git has quoted.
                if line.is_empty() || line.starts_with(b"#") || line.starts_with(b"\"") {
                    return line.to_vec();
                }
                let place = canonical(&plain(&objects.join(OsStr::from_bytes(line))));
                let now = self.now(&place).unwrap_or(place);
                now.into_os_string().into_vec()
            });
            let _ = private::replace(&file, &lines.collect::<Vec<_>>().join(&b'\n'));
        }
    }

    /// Settles `git`, a file or a link that leads to a repository and that was at `old`.
    fn settle_pointer(&self, old: &Path, git: &Path, note: &Path) {
        let Some(target) = target_of(git) else { return };
        let dir = old.parent().unwrap_or(old);
        let target = canonical(&plain(&dir.join(target)));
        let goes = [self.git_dir, &self.files.0]
            .iter()
            .any(|dir| target.starts_with(dir));
        let now = if goes {
            self.now(&target).filter(|now| is_settled(now))
        } else {
            // Its path can be relative, and then it is wrong from here.
            Some(target.clone())
        };
        let Some(now) = now else {
            // A new worktree can get the same place.
            write(git, WITHOUT, note);
            return;
        };
        write(git, LEADS, &now);
        // The repository of a linked worktree knows it by its place. It would forget it at the old
        // one, and with it what only that has checked out.
        let known = now.join("gitdir");
        if let Ok(Some(place)) = read_if_exists(&known) {
            let place = target.join(OsStr::from_bytes(place.trim_ascii_end()));
            if canonical(&plain(&place)) == old {
                let line = [git.as_os_str().as_bytes(), b"\n"].concat();
                let _ = private::replace(&known, &line);
            }
        }
    }
}

/// Every `.git` in `dir`, whatever it is, but none that is in another one or behind a link.
fn found_in(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut dirs = Vec::new();
    if is_dir(dir) {
        dirs.push(dir.to_path_buf());
    }
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            if entry.file_name() == ".git" {
                found.push(entry.path());
            } else if is_dir(&entry.path()) {
                dirs.push(entry.path());
            }
        }
    }
    found
}

/// Whether `path` itself is a directory, and no link to one.
fn is_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

/// Where the file or link `git` leads, or `None` if Git cannot use it.
fn target_of(git: &Path) -> Option<PathBuf> {
    if let Ok(target) = fs::read_link(git) {
        return Some(target);
    }
    let content = read_if_exists(git).ok()??;
    let target = content.strip_prefix(LEADS)?;
    Some(OsStr::from_bytes(target.trim_ascii_end()).into())
}

/// Whether `repository` is there and takes the files around the `.git` that leads to it for its
/// own.
fn is_settled(repository: &Path) -> bool {
    let place = git_of(repository, &["config", "--get", "core.worktree"]).find();
    place.is_ok_and(|place| place.is_none()) && repository.join("HEAD").exists()
}

/// Makes `git` a file with `start` and `path`. If that cannot be written, there is no `git`.
fn write(git: &Path, start: &[u8], path: &Path) {
    // Nobody can change what is in a read-only directory.
    let _ = make_writable(CWD, git.parent().unwrap_or(git));
    let line = [start, path.as_os_str().as_bytes(), b"\n"].concat();
    if private::replace(git, &line).is_err() {
        // As on a full disk. Usually it can still be deleted then.
        let _ = fs::remove_file(git);
    }
}

/// The absolute `path` without `.` and `..`. Nothing has to be there.
fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        if part == Component::ParentDir {
            plain.pop();
        } else {
            plain.push(part);
        }
    }
    plain
}
