//! What the lead has changed in the copy.
//!
//! Git says which files of the commit differ. What else is there is looked for without Git, which
//! does not say that it could not read a directory, nor that there is a repository in one that has
//! files of the commit.
//!
//! A failure to look is always an error, and never means that nothing changed.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, ErrorKind};
use std::ops::ControlFlow;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, FileType, lstat, statat};
use rustix::io::Errno;

use super::dirs;
use super::git::CopyGit;
use crate::Error;
use crate::task_git::file_error;
use crate::worktree::walk::{Seen, walk};

/// The Git directory of the lead in the copy.
pub(super) const GIT_OF_LEAD: &str = ".git";

/// The files of one or more commits, and what became of them in a directory.
#[derive(Debug, Default)]
struct Files {
    tracked: HashSet<PathBuf>,
    /// Those that are there as in one of the commits.
    clean: HashSet<PathBuf>,
}

/// A file that is not as in a commit.
#[derive(Debug)]
struct Different {
    path: PathBuf,
    /// What a person gets to see: the path, or the directory with a `/` at its end if the commit
    /// has nothing in it.
    shown: PathBuf,
}

impl Files {
    /// Adds the files of the commit that is in `index`, as they are in the directory `files`.
    fn add(&mut self, git: &CopyGit<'_>, files: &Path, index: &Path) -> Result<(), Error> {
        let tracked = git.list(files, index, &[])?;
        let mut changed = HashSet::new();
        for path in git.list(files, index, &["--modified"])? {
            // Git compares a link with the content in the repository of the project, and takes it
            // for changed if that is gone.
            if !git.is_link_as_in(files, index, &path)? {
                changed.insert(path);
            }
        }
        let clean = tracked.iter().filter(|path| !changed.contains(*path));
        self.clean.extend(clean.cloned());
        self.tracked.extend(tracked);
        Ok(())
    }

    /// Everything in the directory `files` that is not as in one of the commits, and what is not
    /// there anymore. Empty directories do not count, because Git has none. The Git directory of
    /// the lead is not looked at.
    fn different_in(&self, files: &Path) -> Result<Vec<Different>, Error> {
        let changed = self.tracked.difference(&self.clean);
        let changed = changed.map(|path| Different {
            path: path.clone(),
            shown: path.clone(),
        });
        let mut different: Vec<_> = changed.collect();
        different.extend(others(files, &self.tracked)?);
        Ok(different)
    }

    /// Those of `different` that are the same file for the disk as another one that is as in the
    /// commit, such as `File` if the commit also has `file`. Git has written both, and only one of
    /// them is left. If the lead changes that one, it is found with the other name.
    fn same_files(&self, files: &Path, different: &[Different]) -> HashSet<PathBuf> {
        if different.is_empty() {
            return HashSet::new();
        }
        let file = |path: &Path| {
            let stat = lstat(files.join(path)).ok()?;
            Some((i128::from(stat.st_dev), stat.st_ino))
        };
        let clean = { self.clean.iter() }.filter_map(|path| Some((file(path)?, path)));
        let clean: HashMap<_, _> = clean.collect();
        // A file can also have taken the place of a directory above the path.
        let is_same = |path: &PathBuf| {
            path.ancestors()
                .any(|path| file(path).is_some_and(|file| clean.contains_key(&file)))
        };
        let paths = different.iter().map(|different| &different.path);
        paths.filter(|path| is_same(path)).cloned().collect()
    }
}

/// A directory that the walk goes into.
struct Folder {
    path: PathBuf,
    /// The first directory on the way that has nothing of the commits.
    top: Option<PathBuf>,
}

/// The directories that the `tracked` files are in.
fn folders_of(tracked: &HashSet<PathBuf>) -> HashSet<&Path> {
    let folders = { tracked.iter() }.flat_map(|path| path.ancestors().skip(1));
    folders.collect()
}

/// The files in the directory `files` that are not `tracked`.
fn others(files: &Path, tracked: &HashSet<PathBuf>) -> Result<Vec<Different>, Error> {
    let above = folders_of(tracked);
    let root = dirs::existing(files)?;
    let mut folders = vec![Folder {
        path: PathBuf::new(),
        top: None,
    }];
    let mut found = Vec::new();
    let mut look = |of: usize, seen: &Seen<'_>| -> Result<Option<usize>, Errno> {
        let (parent, name) = match seen {
            Seen::Entry { parent, name } => (parent, name),
            Seen::Failed(error) => return Err(*error),
        };
        let Folder { path, top } = &folders[of];
        let path = path.join(OsStr::from_bytes(name.to_bytes()));
        if path == Path::new(GIT_OF_LEAD) {
            return Ok(None);
        }
        let stat = statat(parent, *name, AtFlags::SYMLINK_NOFOLLOW)?;
        let is_dir = FileType::from_raw_mode(stat.st_mode) == FileType::Directory;
        if is_dir && above.contains(&*path) {
            folders.push(Folder { path, top: None });
            return Ok(Some(folders.len() - 1));
        }
        // Git says whether it is as in the commit.
        if tracked.contains(&path) {
            return Ok(None);
        }
        if is_dir {
            let top = top.clone().unwrap_or_else(|| path.join(""));
            folders.push(Folder {
                path,
                top: Some(top),
            });
            return Ok(Some(folders.len() - 1));
        }
        let shown = top.clone().unwrap_or_else(|| path.clone());
        found.push(Different { path, shown });
        Ok(None)
    };
    let mut failed = None;
    // Without the whole of it, nobody can say what changed.
    let _ = walk(&root, 0, &mut |of, seen| match look(of, &seen) {
        Ok(below) => ControlFlow::Continue(below),
        Err(error) => {
            failed = Some((of, error));
            ControlFlow::Break(())
        }
    });
    match failed {
        Some((of, error)) => {
            let dir = files.join(&folders[of].path);
            Err(file_error(&dir, &error.into()))
        }
        None => Ok(found),
    }
}

/// The paths that the lead has changed in `copy` since Nook checked out `commit` there, without
/// those of `same_file`. They are for a person, sorted. The Git directory of the lead is one path.
pub(super) fn changed(
    git: &CopyGit<'_>,
    copy: &Path,
    commit: &str,
    same_file: &[String],
) -> Result<Vec<String>, Error> {
    let different = looked_at(git, copy)?.1;
    let is_new = |different: &&Different| {
        let path = different.path.as_os_str();
        !same_file.iter().any(|same| OsStr::new(same) == path)
    };
    let mut changed: BTreeSet<_> = { different.iter().filter(is_new) }.map(shown).collect();
    let (of_lead, own) = (copy.join(GIT_OF_LEAD), &git.dir);
    if kind_of(&of_lead)?.is_none()
        || has_more(&of_lead, own, &[commit], Empty::IsNothing)?
        // Without some of its directories, Git takes it for no repository, also if they are empty.
        || has_more(own, &of_lead, &[commit], Empty::Counts)?
    {
        changed.insert(GIT_OF_LEAD.to_owned());
    }
    Ok(changed.into_iter().collect())
}

/// What [`State::At`](crate::lead::record::State::At) has to know of `copy`, where Nook has just
/// checked out a commit. A path that is not UTF-8 is not in it, so it counts as a change.
pub(super) fn same_files(git: &CopyGit<'_>, copy: &Path) -> Result<Vec<String>, Error> {
    let (files, different) = looked_at(git, copy)?;
    let same = files.same_files(copy, &different).into_iter();
    let same = same.filter_map(|path| path.into_os_string().into_string().ok());
    let same: BTreeSet<_> = same.collect();
    Ok(same.into_iter().collect())
}

/// The files in `copy` compared with the index of Nook.
fn looked_at(git: &CopyGit<'_>, copy: &Path) -> Result<(Files, Vec<Different>), Error> {
    let index = git.index();
    // Nook runs one Git at a time here, so this is from one that was killed.
    let lock = index.with_added_extension("lock");
    match fs::remove_file(&lock) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            return Err(file_error(&lock, &error));
        }
        _ => {}
    }
    // Reads the files that the lead has only touched, so that a checkout can replace them. Exits
    // with status 1 if one of them differs.
    git.run(copy, &index, ["update-index", "-q", "--refresh"])
        .find()?;
    let mut files = Files::default();
    files.add(git, copy, &index)?;
    let different = files.different_in(copy)?;
    Ok((files, different))
}

/// The paths in the directory `files` that are not as in one of `commits`, which Nook was checking
/// out there. What is missing does not count. If there is none, nothing is in it that somebody else
/// has written.
pub(super) fn foreign(
    git: &CopyGit<'_>,
    files: &Path,
    commits: &[String],
) -> Result<Vec<String>, Error> {
    // Its index has nothing about the files, so Git reads them all.
    let index = git.scratch.join("foreign-index");
    let mut known = Files::default();
    for commit in commits {
        let tree = git.tree_of(commit)?;
        git.run(files, &index, ["read-tree", "--reset", &tree])
            .run()?;
        known.add(git, files, &index)?;
    }
    let mut different = known.different_in(files)?;
    let same = known.same_files(files, &different);
    different.retain(|different| !same.contains(&different.path));
    let folders = folders_of(&known.tracked);
    let mut foreign = BTreeSet::new();
    for different in &different {
        let path = &*different.path;
        let is_foreign = match kind_of(&files.join(path))? {
            // Where one commit has a file, the other one can have a directory. What is in that was
            // looked at.
            Some(kind) => !(kind.is_dir() && folders.contains(path)),
            None => false,
        };
        if is_foreign {
            foreign.insert(shown(different));
        }
    }
    let of_lead = files.join(GIT_OF_LEAD);
    let commits: Vec<_> = commits.iter().map(String::as_str).collect();
    if kind_of(&of_lead)?.is_some() && has_more(&of_lead, &git.dir, &commits, Empty::IsNothing)? {
        foreign.insert(GIT_OF_LEAD.to_owned());
    }
    Ok(foreign.into_iter().collect())
}

fn shown(different: &Different) -> String {
    different.shown.to_string_lossy().into_owned()
}

/// What is at `path` itself, also a link that leads nowhere. `None` if nothing is.
fn kind_of(path: &Path) -> Result<Option<fs::FileType>, Error> {
    match fs::symlink_metadata(path) {
        Ok(there) => Ok(Some(there.file_type())),
        Err(error) if is_missing(&error) => Ok(None),
        Err(error) => Err(file_error(path, &error)),
    }
}

/// Whether `error` says that nothing is at a path, also because a file is above it.
fn is_missing(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

/// What a directory is worth that only one of two has, if no file is anywhere in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Empty {
    /// Nothing, as for Git. Claude Code makes such directories whenever it starts a command.
    IsNothing,
    Counts,
}

/// Whether the Git directory `this` has something that `other` does not have in the same way. The
/// index and its lock do not count, because Git writes them also when somebody only looks, perhaps
/// right now. `HEAD` can name any of `commits`.
fn has_more(this: &Path, other: &Path, commits: &[&str], empty: Empty) -> Result<bool, Error> {
    let is_head = |contents: &[u8]| {
        let head = contents.strip_suffix(b"\n").unwrap_or(contents);
        commits.iter().any(|commit| commit.as_bytes() == head)
    };
    let mut dirs = vec![PathBuf::new()];
    while let Some(dir) = dirs.pop() {
        let read = this.join(&dir);
        let failed = |error| file_error(&read, &error);
        let kind = fs::symlink_metadata(&read).map_err(failed)?.file_type();
        if !kind.is_dir() {
            return Ok(true);
        }
        for entry in fs::read_dir(&read).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            let kind = entry.file_type().map_err(failed)?;
            let path = dir.join(entry.file_name());
            if kind.is_file() && ["index", "index.lock"].map(Path::new).contains(&&*path) {
                continue;
            }
            let (here, there) = (entry.path(), other.join(&path));
            let known = match fs::symlink_metadata(&there) {
                Ok(known) => known,
                Err(error) if is_missing(&error) => {
                    if kind.is_dir() && empty == Empty::IsNothing {
                        // A file further down is missing there too.
                        dirs.push(path);
                        continue;
                    }
                    return Ok(true);
                }
                Err(error) => return Err(file_error(&there, &error)),
            };
            if kind.is_dir() && known.is_dir() {
                dirs.push(path);
                continue;
            }
            if !kind.is_file() || !known.is_file() {
                return Ok(true);
            }
            // The lead can have made a large one.
            let length = entry.metadata().map_err(failed)?.len();
            if length != known.len() {
                return Ok(true);
            }
            let read = |path: &Path| fs::read(path).map_err(|error| file_error(path, &error));
            let contents = read(&here)?;
            let is_same = if path == Path::new("HEAD") {
                is_head(&contents)
            } else {
                contents == read(&there)?
            };
            if !is_same {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests;
