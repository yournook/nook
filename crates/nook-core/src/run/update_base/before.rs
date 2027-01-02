//! Keeping what an update can change in a worktree, and putting it back.
//!
//! Git writes the files first, then the index, and moves the branch last. If it fails in between,
//! for example because a filter or a hook does, it leaves all of that. The next update would then
//! take these files for changes of the person.
//!
//! Files are never deleted before the new one is complete: it is made beside the old one, which it
//! then replaces. An error ends nothing, so what can be put back is put back.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, ErrorKind, Read as _};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use nook_protocol::base::WhyNotUpdated;
use rustix::fs::{FileType, fsync};
use tokio::time::Instant;

use super::by_git::ByGit;
use super::need::{Listed, no_room};
use super::record::{Index, Record, Touched, Was, copy_of, copy_of_index};
use crate::Error;
use crate::repository::git::git;
use crate::system::below::{Below, Stamp, copy};
use crate::system::environment::Environment;
use crate::system::files::file_error;
use crate::system::paths::is_there;
use crate::system::room::Room;

/// What the update of `branch` in the worktree `place` from one commit to the other can change. The
/// copies go into `dir`, which has [begun](super::record::begin). If there is no room for it, this
/// says so.
pub(super) fn keep(
    room: &Room,
    dir: &Path,
    place: &Path,
    branch: &str,
    (from, to): (&str, &str),
) -> Result<Result<Record, WhyNotUpdated>, Error> {
    let args = ["diff-tree", "-r", "-z", "--no-renames", from, to];
    let listed = git(place, args).bytes()?;
    let listed = list(&listed)?;
    let args = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
    let index = git(place, args).path()?;
    if let Some(why) = no_room(room, dir, (place, &index), &listed)? {
        return Ok(Err(why));
    }
    let below = Below::new(place).map_err(|error| file_error(place, &error))?;
    let (mut files, mut dirs) = (Vec::new(), BTreeSet::new());
    for it in listed {
        let was = read(&below, it.path, &copy_of(dir, files.len()));
        let was = was.map_err(|error| file_error(&place.join(it.path), &error))?;
        let above = { it.path.ancestors().skip(1) }.filter(|above| below.has_dir(above));
        dirs.extend(above.map(Into::into));
        files.push(Touched {
            path: it.path.into(),
            was,
            mode: it.mode,
            blob: it.blob,
        });
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    Ok(Ok(Record {
        place: place.into(),
        branch: branch.to_owned(),
        from: from.to_owned(),
        to: to.to_owned(),
        files,
        dirs,
        index: keep_index(&index, &copy_of_index(dir))?,
        orig_head: orig_head(place)?,
        id: format!("{:x}", now.unwrap_or_default().as_nanos()),
        git: None,
    }))
}

fn list(listed: &[u8]) -> Result<Vec<Listed<'_>>, Error> {
    let mut fields = listed.split(|byte| *byte == 0);
    let mut files = Vec::new();
    while let (Some(of), Some(path)) = (fields.next(), fields.next()) {
        let of = String::from_utf8_lossy(of);
        let of: Vec<_> = of.split(' ').collect();
        let &[was, mode, _, blob, _] = &of[..] else {
            return Err(Error::git("diff-tree", "unexpected output"));
        };
        files.push(Listed {
            path: Path::new(OsStr::from_bytes(path)),
            was: was.trim_start_matches(':').to_owned(),
            mode: mode.to_owned(),
            blob: blob.to_owned(),
        });
    }
    Ok(files)
}

fn read(place: &Below, path: &Path, copied: &Path) -> io::Result<Was> {
    let Some(now) = place.find(path)? else {
        return Ok(Was::Missing);
    };
    Ok(match now.kind {
        FileType::Symlink => Was::Link(place.read_link(path)?.as_path().into()),
        FileType::RegularFile => {
            let copied = new(copied)?;
            copy(&place.open(path)?, &copied)?;
            fsync(copied)?;
            Was::File(now.stamp)
        }
        _ => Was::Dir,
    })
}

fn new(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

fn keep_index(path: &Path, copied: &Path) -> Result<Option<Index>, Error> {
    let keep = || match File::open(path) {
        Ok(index) => {
            let copied = new(copied)?;
            copy(&index, &copied)?;
            fsync(copied)?;
            Ok(true)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    };
    if !keep().map_err(|error| file_error(path, &error))? {
        return Ok(None);
    }
    Ok(Some(Index {
        path: path.into(),
        is_locked: is_there(&lock_of(path))?,
    }))
}

/// For when Git has ended without moving the branch.
pub(super) struct Restore<'a> {
    pub(super) record: &'a Record,
    pub(super) dir: &'a Path,
    pub(super) environment: &'a Environment,
    /// For the filters, all together.
    pub(super) end: Instant,
    /// Whether this Git was just killed, so that it could not delete its lock.
    pub(super) was_killed: bool,
}

/// What is at the path of a file.
#[derive(Debug, PartialEq, Eq)]
enum Now {
    AsBefore,
    /// `None` if nothing is there.
    ByGit(Option<Stamp>),
    ByOthers,
}

/// What `git ls-files` prints.
type Entries = Vec<u8>;

impl Restore<'_> {
    /// Returns the numbers of the files that are not as before, as [`Record::leave`] takes them.
    pub(super) fn run(&self) -> Result<Vec<usize>, Error> {
        let (record, place) = (self.record, self.place()?);
        self.put_orig_head_back();
        let (mut by_git, mut left) = (Vec::new(), Vec::new());
        for (number, file) in record.files.iter().enumerate() {
            if let Err(error) = place.remove(&self.beside(number)) {
                tracing::debug!(%error, "could not delete a file of an earlier try");
            }
            match self.look_at(&place, number) {
                Ok(Now::AsBefore) => {}
                Ok(Now::ByGit(stamp)) => by_git.push((number, stamp)),
                Ok(Now::ByOthers) => left.push(number),
                Err(error) => {
                    warn(file, &error);
                    left.push(number);
                }
            }
        }
        let (last, lock) = (record.files.len(), self.lock_of_git()?);
        if let Some(lock) = &lock
            && self.was_killed
        {
            let _ = fs::remove_file(lock);
        } else if lock.is_some() {
            // It can be that of a Git that the person runs, so only they can tell.
            left.push(last + 1);
        }
        let index = self.changed_index()?;
        if let Some((before, now)) = &index
            && self.others_in(before) != self.others_in(now)
        {
            // Somebody has staged something since, and only they know what belongs together.
            left.extend(by_git.iter().map(|(number, _)| number));
            left.sort_unstable();
            return Ok(left);
        }
        // A new file can be where a directory was, and the other way round.
        by_git.sort_by_key(|(number, _)| !record.files[*number].was_missing());
        for (number, seen) in by_git {
            let file = &record.files[number];
            match self.put_back(&place, number, seen) {
                Ok(true) => {}
                Ok(false) => left.push(number),
                Err(error) => {
                    warn(file, &error);
                    left.push(number);
                }
            }
        }
        if index.is_some()
            && let Err(error) = self.put_index_back()
        {
            tracing::warn!(%error, "could not put the index of Git back");
            left.push(last);
        }
        left.sort_unstable();
        Ok(left)
    }

    /// The branch or the worktree is elsewhere by now, so nothing is put back. Returns the files
    /// that are still as the update left them, and that Git would show as changed.
    pub(super) fn still_by_git(&self) -> Result<Vec<usize>, Error> {
        let place = self.place()?;
        let args = ["status", "--porcelain", "-z", "--no-renames", "-uall"];
        let changed = git(&self.record.place, args).entries()?;
        let changed: BTreeSet<_> = { changed.iter() }.filter_map(|it| it.get(3..)).collect();
        let files = self.record.files.iter().enumerate();
        let changed = files.filter(|(_, file)| {
            let path = file.path.to_string_lossy();
            changed.contains(path.as_ref())
        });
        let by_git = changed.filter(|(number, _)| {
            let now = self.look_at(&place, *number);
            matches!(now, Ok(Now::ByGit(_)))
        });
        Ok(by_git.map(|(number, _)| number).collect())
    }

    fn place(&self) -> Result<Below, Error> {
        let place = &self.record.place;
        Below::new(place).map_err(|error| file_error(place, &error))
    }

    /// A name that only this update has, in the same directory as the file.
    fn beside(&self, number: usize) -> PathBuf {
        let name = format!(".nook-{}-{number}", self.record.id);
        self.record.files[number].path.with_file_name(name)
    }

    fn look_at(&self, place: &Below, number: usize) -> io::Result<Now> {
        let file = &self.record.files[number];
        let now = place.find(&file.path)?;
        let is_as_before = match (&file.was, &now) {
            (Was::Missing, None) => true,
            (Was::Dir, Some(now)) => now.is_dir(),
            (Was::Link(target), Some(now)) => {
                now.kind == FileType::Symlink && place.read_link(&file.path)? == **target
            }
            (Was::File(stamp), Some(now)) => {
                *stamp == now.stamp
                    || (now.kind == FileType::RegularFile
                        && self.is_copy(number, &place.open(&file.path)?)?)
            }
            _ => false,
        };
        if is_as_before {
            return Ok(Now::AsBefore);
        }
        let by_git = ByGit {
            record: self.record,
            place,
            environment: self.environment,
            end: self.end,
        };
        Ok(if by_git.is(file, now.as_ref())? {
            Now::ByGit(now.map(|now| now.stamp))
        } else {
            Now::ByOthers
        })
    }

    /// As after an earlier try that has put it back.
    fn is_copy(&self, number: usize, now: &File) -> io::Result<bool> {
        let copy = File::open(copy_of(self.dir, number))?;
        let (was, is) = (copy.metadata()?, now.metadata()?);
        if (was.len(), was.permissions()) != (is.len(), is.permissions()) {
            return Ok(false);
        }
        let mut now = BufReader::new(now).bytes();
        for was in BufReader::new(copy).bytes() {
            if Some(was?) != now.next().transpose()? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Returns `false` if somebody else has changed it since it was `seen`.
    fn put_back(&self, place: &Below, number: usize, seen: Option<Stamp>) -> io::Result<bool> {
        let Touched { path, was, .. } = &self.record.files[number];
        if place.has_dir(path) && place.remove_dir(path).is_err() {
            // Somebody else has put something into the directory that Git made there.
            return Ok(false);
        }
        let is_as_seen = || {
            let now = place.find(path)?;
            Ok::<_, io::Error>(now.is_none_or(|now| Some(now.stamp) == seen))
        };
        let beside = self.beside(number);
        match was {
            Was::Missing => {
                if !is_as_seen()? {
                    return Ok(false);
                }
                place.remove(path)?;
                for dir in path.ancestors().skip(1) {
                    // Somebody else can have put something there.
                    if self.record.dirs.contains(dir) || place.remove_dir(dir).is_err() {
                        break;
                    }
                }
                return Ok(true);
            }
            Was::Dir => {
                if !is_as_seen()? {
                    return Ok(false);
                }
                place.remove(path)?;
                return place.create_dir(path).map(|()| true);
            }
            Was::Link(target) => {
                create_above(place, path)?;
                place.create_link(&beside, target)?;
            }
            Was::File(_) => {
                create_above(place, path)?;
                self.copy_to(&place.create(&beside)?, number)
                    .inspect_err(|_| drop(place.remove(&beside)))?;
            }
        }
        // Right before the rename, because to copy can take long.
        let is_back = is_as_seen().and_then(|is_as_seen| {
            if is_as_seen {
                place.rename(&beside, path)?;
            }
            Ok(is_as_seen)
        });
        if !matches!(is_back, Ok(true)) {
            place.remove(&beside)?;
        }
        is_back
    }

    fn copy_to(&self, new: &File, number: usize) -> io::Result<()> {
        copy(&File::open(copy_of(self.dir, number))?, new)?;
        // The copies go after this.
        new.sync_all()
    }

    /// That of the index, if it was not there before.
    fn lock_of_git(&self) -> Result<Option<PathBuf>, Error> {
        let index = { self.record.index.iter() }.find(|index| !index.is_locked);
        let Some(lock) = index.map(|index| lock_of(&index.path)) else {
            return Ok(None);
        };
        Ok(is_there(&lock)?.then_some(lock))
    }

    fn put_orig_head_back(&self) {
        let place = &self.record.place;
        let put = || {
            let now = orig_head(place)?;
            if now == self.record.orig_head || now.as_ref() != Some(&self.record.from) {
                return Ok(());
            }
            match &self.record.orig_head {
                Some(commit) => git(place, ["update-ref", "ORIG_HEAD", commit]).run(),
                None => git(place, ["update-ref", "-d", "ORIG_HEAD"]).run(),
            }
        };
        if let Err(error) = put() {
            tracing::warn!(%error, "could not put ORIG_HEAD back");
        }
    }

    /// The entries before and now, without what Git knows of the files on the disk. `None` if they
    /// are the same.
    fn changed_index(&self) -> Result<Option<(Entries, Entries)>, Error> {
        if self.record.index.is_none() {
            return Ok(None);
        }
        let entries = || git(&self.record.place, ["ls-files", "--stage", "-z"]);
        let copy = copy_of_index(self.dir);
        let before = entries().env("GIT_INDEX_FILE", copy).bytes()?;
        let now = entries().bytes()?;
        Ok((before != now).then_some((before, now)))
    }

    /// The entries of files that the update does not touch.
    fn others_in<'e>(&self, entries: &'e [u8]) -> Vec<&'e [u8]> {
        let touched: BTreeSet<_> = { self.record.files.iter() }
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

    /// With the lock of Git, so that nobody else writes it meanwhile.
    fn put_index_back(&self) -> Result<(), Error> {
        let Some(index) = &self.record.index else {
            return Ok(());
        };
        let lock = lock_of(&index.path);
        let put = || {
            let new = new(&lock)?;
            let written = File::open(copy_of_index(self.dir))
                .and_then(|old| copy(&old, &new))
                .and_then(|()| new.sync_all())
                .and_then(|()| fs::rename(&lock, &*index.path));
            written.inspect_err(|_| drop(fs::remove_file(&lock)))
        };
        put().map_err(|error| file_error(&lock, &error))
    }
}

fn create_above(place: &Below, path: &Path) -> io::Result<()> {
    path.parent()
        .map_or(Ok(()), |above| place.create_dir(above))
}

fn warn(file: &Touched, error: &io::Error) {
    tracing::warn!(path = %file.path.display(), %error, "could not put a file back");
}

pub(super) fn lock_of(index: &Path) -> PathBuf {
    index.with_added_extension("lock")
}

fn orig_head(place: &Path) -> Result<Option<String>, Error> {
    git(place, ["rev-parse", "--verify", "--quiet", "ORIG_HEAD"]).line()
}

#[cfg(test)]
mod tests;
