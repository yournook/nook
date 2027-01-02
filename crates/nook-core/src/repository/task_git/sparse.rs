//! Files that a sparse checkout leaves out of the worktree.
//!
//! An index that is filled from a commit does not say that a file is left out, so Git takes it for
//! deleted. The bit `skip-worktree` says it. Only a file that is outside the patterns and not there
//! gets the bit here, because one that is there would be lost with the worktree. The bits that an
//! index has already do not count, because an agent can set them on any file. The patterns are one
//! of the [settings](crate::run::refs::GitSettings) that must not change while a task runs.

pub(crate) mod staged;

use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::{collections::HashSet, ffi::OsStr};

use rustix::io::Errno;

use super::TaskGit;
use crate::Error;
use crate::repository::git::Git;
use crate::system::files::{file_error, read_if_exists, remove};

pub(crate) const PATTERNS: &str = "info/sparse-checkout";

/// How `git ls-files -t` begins the line of a file in conflict.
const IN_CONFLICT: &[u8] = b"M ";

#[derive(Debug, Default)]
pub(super) struct Outside {
    all: HashSet<Vec<u8>>,
    gone: HashSet<Vec<u8>>,
    in_conflict: HashSet<Vec<u8>>,
}

impl TaskGit {
    /// Returns the files outside the patterns. Those that are not there get the bit in `index`, and
    /// no others. A file in conflict cannot get it.
    pub(super) fn mark_left_out(&self, index: &Path) -> Result<Outside, Error> {
        let mut outside = Outside::default();
        if !self.has_patterns()? {
            return Ok(outside);
        }
        let entries = self.git_in(&self.worktree, index, ["ls-files", "-t", "-z"]);
        let entries = entries.bytes()?;
        // A letter and a space are before each path.
        let entries = entries.split(|&byte| byte == 0);
        let files: Vec<_> = entries.filter_map(|it| it.split_at_checked(2)).collect();
        if files.is_empty() {
            // Git would refuse to look for any.
            return Ok(outside);
        }
        let marked = files.iter().filter(|(kind, _)| *kind == b"S ");
        let marked: Vec<_> = marked.map(|&(_, path)| path).collect();
        // Git takes each file with the bit for one outside.
        self.set_bits(index, "--no-skip-worktree", &marked)?;
        let inside = self.printed_inside(index)?;
        let inside: HashSet<&[u8]> = inside.split(|&byte| byte == b'\n').collect();
        let mut to_mark = Vec::new();
        for (kind, path) in files {
            if inside.contains(&*[b"rm '", path, b"'"].concat()) {
                continue;
            }
            let file = Path::new(OsStr::from_bytes(path));
            // It is on several lines.
            let is_unclear = path.contains(&b'\n');
            if is_unclear && self.is_in_sparse_checkout(index, file)? {
                continue;
            }
            outside.all.insert(path.to_vec());
            if kind == IN_CONFLICT {
                outside.in_conflict.insert(path.to_vec());
            }
            if self.is_gone(file)? {
                outside.gone.insert(path.to_vec());
                if kind != IN_CONFLICT {
                    to_mark.push(path);
                }
            }
        }
        self.set_bits(index, "--skip-worktree", &to_mark)?;
        Ok(outside)
    }

    /// Writes the index of the worktree itself to `copy`, see
    /// [`mark_left_out`](Self::mark_left_out). `None`, without a copy, if there is no sparse
    /// checkout or no such index.
    pub(super) fn copy_marked(&self, copy: &Path) -> Result<Option<Outside>, Error> {
        if self.has_patterns()? && self.copy_own(copy)? {
            return self.mark_left_out(copy).map(Some);
        }
        Ok(None)
    }

    /// Writes the index of the worktree itself to `copy`, without the bits that make Git pass over a
    /// file, apart from those of [`mark_left_out`](Self::mark_left_out).
    pub(super) fn copy_unmarked(&self, copy: &Path) -> Result<(), Error> {
        // Git reads the patterns too, and would wait if they are a FIFO.
        self.has_patterns()?;
        // Left by a crash, and there may be no index now.
        remove(copy)?;
        self.copy_own(copy)?;
        let entries = self.git_in(&self.worktree, copy, ["ls-files", "-v", "-z"]);
        let entries = entries.bytes()?;
        let entries = entries.split(|&byte| byte == 0);
        // A letter and a space are before each path.
        let files: Vec<_> = entries.filter_map(|it| it.split_at_checked(2)).collect();
        for (option, is_marked) in [
            (
                "--no-assume-unchanged",
                u8::is_ascii_lowercase as fn(&u8) -> bool,
            ),
            ("--no-skip-worktree", |kind| {
                kind.eq_ignore_ascii_case(&b'S')
            }),
        ] {
            let marked = files.iter().filter(|(kind, _)| is_marked(&kind[0]));
            let marked: Vec<_> = marked.map(|&(_, path)| path).collect();
            self.set_bits(copy, option, &marked)?;
        }
        self.mark_left_out(copy).map(drop)
    }

    pub(super) fn copy_own(&self, copy: &Path) -> Result<bool, Error> {
        let own = self.git_dir.join("index");
        // Before the content, so that it is never too new.
        let modified = fs::metadata(&own).and_then(|found| found.modified());
        let Some(content) = read_if_exists(&own)? else {
            return Ok(false);
        };
        // Left by a crash. Git would refuse to change the copy.
        remove(&copy.with_extension("own.lock"))?;
        // Git reads a file again if it is as new as the index, so the copy must not look newer.
        modified
            .and_then(|modified| {
                fs::write(copy, content)?;
                File::options()
                    .write(true)
                    .open(copy)?
                    .set_modified(modified)
            })
            .map_err(|error| file_error(copy, &error))?;
        Ok(true)
    }

    /// A setting can still turn the sparse checkout off, and then Git takes every file for one
    /// inside.
    pub(super) fn has_patterns(&self) -> Result<bool, Error> {
        let patterns = self.git_dir.join(PATTERNS);
        match fs::metadata(&patterns) {
            Ok(found) if found.is_file() => Ok(true),
            // Git would wait for a writer of a FIFO.
            Ok(_) => Err(Error::other(format!(
                "could not use {}: it is not a file",
                patterns.display()
            ))),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(file_error(&patterns, &error)),
        }
    }

    /// Git prints `rm '<path>'` on a line for each file inside the patterns, and removes nothing.
    /// It goes by the rule by which `git add` stages a file. `git sparse-checkout check-rules`
    /// needs Git 2.41.
    fn printed_inside(&self, index: &Path) -> Result<Vec<u8>, Error> {
        let list = ["rm", "-r", "--cached", "--dry-run", "--force", "--", ":/"];
        // In the worktree, Git refuses this if there are submodules and somebody has changed the
        // `.gitmodules`.
        let elsewhere = self.git_dir.join("info");
        // It ends with 1 if everything is outside.
        let inside = self.git_in(&elsewhere, index, list).find()?;
        Ok(inside.unwrap_or_default())
    }

    pub(crate) fn is_gone(&self, path: &Path) -> Result<bool, Error> {
        let path = self.worktree.join(path);
        let Err(error) = fs::symlink_metadata(&path) else {
            return Ok(false);
        };
        match Errno::from_io_error(&error) {
            // The last two are for a name that the file system cannot have.
            Some(Errno::NOENT | Errno::NOTDIR | Errno::NAMETOOLONG | Errno::ILSEQ) => Ok(true),
            _ => Err(file_error(&path, &error)),
        }
    }

    pub(super) fn set_bits(
        &self,
        index: &Path,
        option: &str,
        paths: &[&[u8]],
    ) -> Result<(), Error> {
        if paths.is_empty() {
            return Ok(());
        }
        let set = ["update-index", option, "-z", "--stdin"];
        self.feed(index, &set, &paths.join(&0))
    }

    pub(super) fn feed(&self, index: &Path, args: &[&str], input: &[u8]) -> Result<(), Error> {
        self.fed(index, args, input, Git::run)
    }

    /// `input` can be more than fits into arguments.
    pub(super) fn fed<T>(
        &self,
        index: &Path,
        args: &[&str],
        input: &[u8],
        run: impl FnOnce(Git) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let list = index.with_extension("paths");
        let opened = fs::write(&list, input).and_then(|()| File::open(&list));
        let fed = opened
            .map_err(|error| file_error(&list, &error))
            .and_then(|opened| {
                let git = self.git_in(&self.worktree, index, args);
                run(git.input(opened))
            });
        remove(&list)?;
        fed
    }
}

fn displayed(path: &[u8]) -> String {
    String::from_utf8_lossy(path).replace(char::is_control, "?")
}

#[cfg(test)]
mod tests;
