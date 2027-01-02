//! What an update can change in a worktree, as it was before.
//!
//! Git writes the files first, then the index, and moves the branch last. If it fails in between,
//! for example because a filter or a hook does, it leaves all of that. The next update would then
//! take these files for changes of the person.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, symlink};
use std::path::{Path, PathBuf};

use crate::Error;
use crate::repository::git::{Git, Hooks, git};
use crate::system::environment::Environment;
use crate::system::files::file_error;
use crate::system::paths::is_there;

const MISSING: &str = "000000";
const SUBMODULE: &str = "160000";

#[derive(Debug)]
pub(super) struct Before<'a> {
    place: &'a Path,
    environment: &'a Environment,
    files: Vec<Touched>,
    /// The directories that were there, of those with one of the files.
    dirs: BTreeSet<PathBuf>,
    index: Option<Index>,
    /// Git writes it before it changes the first file.
    orig_head: Option<String>,
}

/// A file that the update adds, changes, or deletes.
#[derive(Debug)]
struct Touched {
    /// Relative to the worktree.
    path: PathBuf,
    was: Was,
    /// The mode and the blob in the commit that the branch moves to.
    to: (String, String),
}

#[derive(Debug)]
enum Was {
    Missing,
    /// The directory of a submodule, or something else of the person.
    Dir,
    Link(PathBuf),
    File {
        copy: PathBuf,
        stamp: Stamp,
    },
}

/// Another one says that the file may have changed.
type Stamp = [i64; 5];

#[derive(Debug)]
struct Index {
    path: PathBuf,
    copy: PathBuf,
    /// Without what Git knows of the files on the disk.
    entries: Vec<u8>,
    is_locked: bool,
}

impl<'a> Before<'a> {
    /// The copies go into `copies`, which is an empty directory. The `place` has the commit `from`
    /// checked out.
    pub(super) fn keep(
        place: &'a Path,
        environment: &'a Environment,
        copies: &Path,
        (from, to): (&str, &str),
    ) -> Result<Self, Error> {
        let args = ["diff-tree", "-r", "-z", "--no-renames", from, to];
        let listed = git(place, args).bytes()?;
        let mut fields = listed.split(|byte| *byte == 0);
        let (mut files, mut dirs) = (Vec::new(), BTreeSet::new());
        while let (Some(of), Some(path)) = (fields.next(), fields.next()) {
            let of = String::from_utf8_lossy(of);
            let of: Vec<_> = of.split(' ').collect();
            let &[_, mode, _, blob, _] = &of[..] else {
                return Err(Error::git("diff-tree", "unexpected output"));
            };
            let path = PathBuf::from(OsStr::from_bytes(path));
            let copy = copies.join(files.len().to_string());
            let was = Was::read(place, &path, copy).map_err(|error| file_error(&path, &error))?;
            let above = path.ancestors().skip(1);
            dirs.extend(
                above
                    .filter(|dir| is_dir(&place.join(dir)))
                    .map(Path::to_owned),
            );
            files.push(Touched {
                path,
                was,
                to: (mode.to_owned(), blob.to_owned()),
            });
        }
        Ok(Self {
            place,
            environment,
            files,
            dirs,
            index: Index::keep(place, copies.join("index"))?,
            orig_head: orig_head(place)?,
        })
    }

    /// Git has ended without moving the branch. Returns the files that stay as they are, because
    /// they are neither as before nor as Git writes them, so somebody else has changed them.
    ///
    /// Nothing else is lost: Git changes no file that is not as in the commit before.
    pub(super) fn restore(&self, was_killed: bool) -> Result<Vec<PathBuf>, Error> {
        if orig_head(self.place)? != self.orig_head {
            let orig_head = match &self.orig_head {
                Some(commit) => git(self.place, ["update-ref", "ORIG_HEAD", commit]),
                None => git(self.place, ["update-ref", "-d", "ORIG_HEAD"]),
            };
            orig_head.run()?;
        }
        let (mut by_git, mut by_others) = (Vec::new(), Vec::new());
        for file in &self.files {
            if file.was.is_still(&self.place.join(&file.path)) {
            } else if self.is_by_git(file)? {
                by_git.push(file);
            } else {
                by_others.push(file.path.clone());
            }
        }
        let entries = entries(self.place)?;
        let index = self.index.as_ref().filter(|it| it.entries != entries);
        if by_git.is_empty() && index.is_none() {
            return Ok(Vec::new());
        }
        if index.is_some_and(|index| self.others_in(&index.entries) != self.others_in(&entries)) {
            // Somebody has staged something since, and only they know what belongs together.
            let of_git = by_git.into_iter().map(|file| file.path.clone());
            return Ok(of_git.chain(by_others).collect());
        }
        // A new file can be where a directory was, and the other way round.
        let (new, old): (Vec<_>, Vec<_>) = { by_git.into_iter() }.partition(|it| it.is_new());
        for file in new {
            self.remove(&file.path)?;
        }
        for file in old {
            let at = self.place.join(&file.path);
            // Somebody else has put something into the directory that Git made there.
            if is_dir(&at) {
                by_others.push(file.path.clone());
                continue;
            }
            { file.was.put_back(&at) }.map_err(|error| file_error(&at, &error))?;
        }
        if let Some(index) = index {
            index.put_back(was_killed)?;
        }
        Ok(by_others)
    }

    /// The entries of files that the update does not touch.
    fn others_in<'e>(&self, entries: &'e [u8]) -> Vec<&'e [u8]> {
        let touched: BTreeSet<_> = { self.files.iter() }
            .map(|file| file.path.as_os_str().as_bytes())
            .collect();
        let entries = entries.split(|byte| *byte == 0);
        entries
            .filter(|entry| {
                let path = entry.splitn(2, |byte| *byte == b'\t').nth(1);
                path.is_some_and(|path| !touched.contains(path))
            })
            .collect()
    }

    fn is_by_git(&self, file: &Touched) -> Result<bool, Error> {
        let at = self.place.join(&file.path);
        let Ok(now) = at_place(self.place, &file.path) else {
            return Ok(false);
        };
        // Git deletes a file before it writes the new one.
        let Some(now) = now else {
            return Ok(true);
        };
        let (mode, blob) = &file.to;
        if now.is_dir() {
            let has_new = |it: &Touched| it.path != file.path && it.path.starts_with(&file.path);
            return Ok(mode == SUBMODULE || self.files.iter().any(has_new));
        }
        if mode == MISSING {
            return Ok(false);
        }
        if now.is_symlink() {
            let target = fs::read_link(&at).map_err(|error| file_error(&at, &error))?;
            let written = git(self.place, ["cat-file", "blob", blob]).bytes()?;
            return Ok(target.as_os_str().as_bytes() == written);
        }
        let path = file.path.as_os_str();
        let content = Git::new(Hooks::Off, Some(self.environment), self.place)
            .args(["hash-object", "--path"])
            .args([path, OsStr::new("--"), path])
            .output()?;
        // A filter that fails now has not made the file either.
        Ok(content.status.success() && content.stdout.trim_ascii() == blob.as_bytes())
    }

    /// With the directories that Git has made for it.
    fn remove(&self, path: &Path) -> Result<(), Error> {
        let at = self.place.join(path);
        let removed = if is_dir(&at) {
            fs::remove_dir(&at)
        } else {
            fs::remove_file(&at)
        };
        match removed {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                return Err(file_error(&at, &error));
            }
            _ => {}
        }
        for dir in path.ancestors().skip(1) {
            // Somebody else can have put something there.
            if self.dirs.contains(dir) || fs::remove_dir(self.place.join(dir)).is_err() {
                break;
            }
        }
        Ok(())
    }
}

impl Touched {
    fn is_new(&self) -> bool {
        matches!(self.was, Was::Missing)
    }
}

impl Was {
    fn read(place: &Path, path: &Path, copy: PathBuf) -> io::Result<Self> {
        let at = place.join(path);
        let Some(now) = at_place(place, path)? else {
            return Ok(Self::Missing);
        };
        if now.is_symlink() {
            return fs::read_link(at).map(Self::Link);
        }
        if now.is_file() {
            fs::copy(at, &copy)?;
            let stamp = stamp(&now);
            return Ok(Self::File { copy, stamp });
        }
        Ok(Self::Dir)
    }

    fn is_still(&self, at: &Path) -> bool {
        let now = fs::symlink_metadata(at);
        match self {
            Self::Missing => now.is_err(),
            Self::Dir => now.is_ok_and(|now| now.is_dir()),
            Self::Link(target) => fs::read_link(at).is_ok_and(|now| now == *target),
            Self::File { stamp, .. } => now.is_ok_and(|now| self::stamp(&now) == *stamp),
        }
    }

    fn put_back(&self, at: &Path) -> io::Result<()> {
        if let Some(dir) = at.parent() {
            fs::create_dir_all(dir)?;
        }
        match fs::remove_file(at) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        match self {
            Self::Missing => Ok(()),
            Self::Dir => fs::create_dir(at),
            Self::Link(target) => symlink(target, at),
            Self::File { copy, .. } => fs::copy(copy, at).map(drop),
        }
    }
}

impl Index {
    fn keep(place: &Path, copy: PathBuf) -> Result<Option<Self>, Error> {
        let args = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
        let path = git(place, args).path()?;
        let index = match fs::copy(&path, &copy) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(file_error(&path, &error)),
            Ok(_) => Self {
                is_locked: is_there(&lock_of(&path))?,
                path,
                copy,
                entries: entries(place)?,
            },
        };
        Ok(Some(index))
    }

    /// With the lock of Git, so that nobody else writes it meanwhile.
    fn put_back(&self, was_killed: bool) -> Result<(), Error> {
        let lock = lock_of(&self.path);
        if was_killed && !self.is_locked {
            // It is that of the Git that could not delete it anymore.
            let _ = fs::remove_file(&lock);
        }
        let put = || {
            let mut options = OpenOptions::new();
            let new = options.write(true).create_new(true).open(&lock)?;
            let written = File::open(&self.copy)
                .and_then(|mut old| io::copy(&mut old, &mut &new))
                .and_then(|_| new.set_permissions(fs::metadata(&self.copy)?.permissions()))
                .and_then(|()| fs::rename(&lock, &self.path));
            written.inspect_err(|_| {
                let _ = fs::remove_file(&lock);
            })
        };
        put().map_err(|error| file_error(&lock, &error))
    }
}

fn lock_of(index: &Path) -> PathBuf {
    index.with_added_extension("lock")
}

fn entries(place: &Path) -> Result<Vec<u8>, Error> {
    git(place, ["ls-files", "--stage", "-z"]).bytes()
}

fn orig_head(place: &Path) -> Result<Option<String>, Error> {
    git(place, ["rev-parse", "--verify", "--quiet", "ORIG_HEAD"]).line()
}

/// `None` also if a link or a file is above it, because Git writes nothing beyond that.
fn at_place(place: &Path, path: &Path) -> io::Result<Option<Metadata>> {
    let above = path.ancestors().skip(1);
    if !above.map(|dir| place.join(dir)).all(|dir| is_dir(&dir)) {
        return Ok(None);
    }
    match fs::symlink_metadata(place.join(path)) {
        Ok(now) => Ok(Some(now)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn is_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|now| now.is_dir())
}

fn stamp(now: &Metadata) -> Stamp {
    [
        now.ino().cast_signed(),
        now.size().cast_signed(),
        now.mtime(),
        now.mtime_nsec(),
        now.ctime_nsec() ^ now.ctime(),
    ]
}
