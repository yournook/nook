//! Deleting a directory that a program of a task has filled.
//!
//! Such a program can leave directories that it made read-only, as Go does with its modules, and
//! links to anywhere. So each directory is opened from the one that has it, without following a
//! link, and gets the permission to be emptied first. They can be as deep as the program liked, see
//! [`Descent`].

#[cfg(not(target_os = "linux"))]
mod macos;

use std::ffi::{CStr, CString, OsStr};
use std::io;
use std::mem::replace;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, openat, statat, unlinkat};
use rustix::io::Errno;
use rustix::path::Arg;

#[cfg(not(target_os = "linux"))]
pub(crate) use self::macos::make_writable;
use crate::descent::Descent;

/// How a directory is opened, so that a link in its place is an error.
pub(crate) const NO_LINK: OFlags = OFlags::DIRECTORY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// How many of the files that could not be deleted are named.
const NAMED: usize = 3;

/// What became of files that were to be deleted. One that cannot be deleted does not keep the
/// others.
#[derive(Debug, Default)]
pub(crate) struct Deletion {
    /// How many files and directories are gone.
    pub(crate) removed: u64,
    /// How many bytes they had on the disk. Those of a file count with its last link.
    pub(crate) freed: u64,
    /// The first of those that could not be deleted, with the reasons.
    left: Vec<(PathBuf, Errno)>,
    number_left: usize,
}

/// Deletes `path`, if it is there, with everything in it. A link is deleted itself, also if it
/// takes the place of a directory meanwhile.
///
/// Fails if something is left, with the reason of the first file.
pub(crate) fn remove_all(path: &Path) -> io::Result<()> {
    let mut deletion = Deletion::default();
    deletion.delete(path);
    match deletion.left.first() {
        Some(&(_, error)) => Err(error.into()),
        None => Ok(()),
    }
}

impl Deletion {
    /// Deletes `path` as [`remove_all`] does.
    pub(crate) fn delete(&mut self, path: &Path) {
        self.remove(CWD, path, path);
    }

    /// Deletes everything in the directory `dir` except the entries `kept`.
    pub(crate) fn delete_others(&mut self, dir: &Path, kept: &[&CStr]) {
        let emptied = make_writable(CWD, dir)
            .and_then(|()| openat(CWD, dir, NO_LINK, Mode::empty()))
            .and_then(|opened| self.empty(&opened, dir, kept));
        if let Err(error) = emptied {
            self.keep(dir, error);
        }
    }

    /// Notes that what is at `path` could not be deleted because of `error`.
    pub(crate) fn keep(&mut self, path: &Path, error: Errno) {
        self.number_left += 1;
        if self.number_left <= NAMED {
            self.left.push((path.to_owned(), error));
        }
    }

    /// The first files that could not be deleted, each with the reason, and how many others there
    /// are. `None` if everything is gone.
    pub(crate) fn left(&self) -> Option<String> {
        let mut parts: Vec<String> = { self.left.iter() }
            .map(|(path, error)| {
                let path = path.to_string_lossy().replace(char::is_control, "?");
                format!("{path}: {}", io::Error::from(*error))
            })
            .collect();
        if self.number_left > NAMED {
            parts.push(format!("and {} more", self.number_left - NAMED));
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    /// Deletes the entry `name` of `parent`, whose path is `path`.
    pub(crate) fn remove(&mut self, parent: impl AsFd, name: impl Arg + Copy, path: &Path) {
        let removed = self.unlink(&parent, name).and_then(|dir| match dir {
            Some((dir, freed)) if self.empty(&dir, path, &[])? => {
                self.remove_dir(parent, name, freed)
            }
            _ => Ok(()),
        });
        self.is_gone(path, removed);
    }

    /// Whether what has the `path` is gone, also if somebody else has deleted it.
    fn is_gone(&mut self, path: &Path, removed: Result<(), Errno>) -> bool {
        match removed {
            Ok(()) | Err(Errno::NOENT) => true,
            Err(error) => {
                self.keep(path, error);
                false
            }
        }
    }

    /// Deletes the entry `name` of `parent`, unless it is a directory. Then this opens it, and also
    /// returns how many bytes come free with it.
    fn unlink(
        &mut self,
        parent: impl AsFd,
        name: impl Arg + Copy,
    ) -> Result<Option<(OwnedFd, u64)>, Errno> {
        let found = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
        // A block has this size here, whatever the disk has.
        let bytes = u64::try_from(found.st_blocks).unwrap_or_default() * 512;
        if FileType::from_raw_mode(found.st_mode) == FileType::Directory {
            make_writable(&parent, name)?;
            let dir = openat(&parent, name, NO_LINK, Mode::empty())?;
            return Ok(Some((dir, bytes)));
        }
        unlinkat(&parent, name, AtFlags::empty())?;
        self.removed += 1;
        if found.st_nlink == 1 {
            self.freed += bytes;
        }
        Ok(None)
    }

    fn remove_dir(&mut self, parent: impl AsFd, name: impl Arg, freed: u64) -> Result<(), Errno> {
        unlinkat(parent, name, AtFlags::REMOVEDIR)?;
        self.removed += 1;
        self.freed += freed;
        Ok(())
    }

    /// Deletes everything in `dir`, whose path is `path`, except `kept`. Returns whether it is gone.
    fn empty(&mut self, dir: &OwnedFd, path: &Path, kept: &[&CStr]) -> Result<bool, Errno> {
        let mut names = names_in(dir)?;
        names.retain(|name| !kept.contains(&&**name));
        let mut way = Descent::new(dir);
        let mut path = path.to_owned();
        let mut level = Level::new(names, 0);
        let mut above = Vec::new();
        loop {
            if let Some(name) = level.names.next() {
                path.push(OsStr::from_bytes(name.to_bytes()));
                match self.go_into(&mut way, &name) {
                    Ok(Some(inner)) => {
                        above.push(replace(&mut level, inner));
                        continue;
                    }
                    removed => level.is_empty &= self.is_gone(&path, removed.map(drop)),
                }
            } else {
                let Some((outer, name)) = above.pop().zip(way.leave()) else {
                    return Ok(level.is_empty);
                };
                let inner = replace(&mut level, outer);
                let is_gone = inner.is_empty && {
                    let here = way.here();
                    let removed = here.and_then(|here| self.remove_dir(here, &*name, inner.freed));
                    self.is_gone(&path, removed)
                };
                if !is_gone {
                    level.is_empty = false;
                }
            }
            path.pop();
        }
    }

    /// Deletes `name` in the directory that the `way` leads to. If it is a directory, this goes on
    /// into it instead, and returns what is to be deleted there.
    fn go_into(&mut self, way: &mut Descent<'_>, name: &CStr) -> Result<Option<Level>, Errno> {
        let Some((dir, freed)) = self.unlink(way.here()?, name)? else {
            return Ok(None);
        };
        let names = names_in(&dir)?;
        way.enter(name, dir)?;
        Ok(Some(Level::new(names, freed)))
    }
}

/// A directory that is being emptied.
struct Level {
    /// What is still to be deleted in it.
    names: std::vec::IntoIter<CString>,
    /// Whether everything before that is gone.
    is_empty: bool,
    /// How many bytes come free with the directory itself.
    freed: u64,
}

impl Level {
    fn new(names: Vec<CString>, freed: u64) -> Self {
        Self {
            names: names.into_iter(),
            is_empty: true,
            freed,
        }
    }
}

/// The names in `dir`, read before anything there changes.
pub(crate) fn names_in(dir: &OwnedFd) -> Result<Vec<CString>, Errno> {
    let names = Dir::read_from(dir)?.map(|entry| Ok(entry?.file_name().to_owned()));
    let mut names: Vec<_> = names.collect::<Result<_, Errno>>()?;
    names.retain(|name| ![c".", c".."].contains(&&**name));
    Ok(names)
}

/// Lets the user list and change the directory `name` in `parent`. It never does that to what a
/// link leads to, and fails for anything else than a directory.
#[cfg(target_os = "linux")]
pub(crate) fn make_writable(parent: impl AsFd, name: impl Arg) -> Result<(), Errno> {
    use std::os::fd::AsRawFd as _;

    // Linux cannot change the mode of a path without following a link. This opens the
    // directory also without a permission for it, but only its name in `/proc` can be used then.
    let dir = openat(parent, name, NO_LINK.union(OFlags::PATH), Mode::empty())?;
    let name = format!("/proc/self/fd/{}", dir.as_raw_fd());
    rustix::fs::chmod(name, Mode::RWXU)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    use nook_test_support::TempHome;
    use rustix::fs::mkdirat;

    use super::*;
    use crate::descent::tests::{LEVELS, make_deep};

    fn delete_others(dir: &Path, kept: &CStr) -> Deletion {
        let mut deletion = Deletion::default();
        deletion.delete_others(dir, &[kept]);
        deletion
    }

    fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn directories_without_permissions_go_but_a_link_changes_nothing_where_it_leads() {
        let home = TempHome::new();
        let mine = home.path().join("mine");
        fs::create_dir(&mine).unwrap();
        fs::write(mine.join("file"), "x").unwrap();
        set_mode(&mine, 0o500);
        let dir = home.path().join("dir");
        for mode in [0o500, 0o300, 0o000] {
            let locked = dir.join(format!("a/{mode:o}"));
            fs::create_dir_all(locked.join("inner")).unwrap();
            fs::write(locked.join("inner/file"), "x").unwrap();
            symlink(&mine, locked.join("link")).unwrap();
            set_mode(&locked.join("inner"), mode);
            set_mode(&locked, mode);
        }
        set_mode(&dir, 0o500);

        remove_all(&dir).unwrap();

        assert!(fs::symlink_metadata(&dir).is_err());
        let mode = fs::metadata(&mine).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o500);
        assert!(mine.join("file").exists());
        set_mode(&mine, 0o700);
        remove_all(&dir).expect("there is nothing");
    }

    /// More levels than the daemon can have files open, and than a path of the system can have.
    #[test]
    fn directories_go_however_deep_they_are() {
        let home = TempHome::new();
        let dir = home.path().join("dir");
        fs::create_dir(&dir).unwrap();
        let deepest = make_deep(&dir);
        // The first one is needed again after everything below it.
        let first = openat(CWD, &dir, NO_LINK, Mode::empty()).unwrap();
        for parent in [deepest, first] {
            for name in ["a", "z"] {
                mkdirat(&parent, name, Mode::RWXU).unwrap();
            }
        }

        let mut deletion = Deletion::default();
        deletion.delete(&dir);

        assert_eq!(deletion.left(), None);
        assert_eq!(deletion.removed, 1 + LEVELS as u64 + 4);
        assert!(!dir.exists());
    }

    #[test]
    fn a_link_and_a_file_go_themselves() {
        let home = TempHome::new();
        let file = home.path().join("file");
        let link = home.path().join("link");
        fs::write(&file, "x").unwrap();
        symlink(home.path(), &link).unwrap();

        let left = delete_others(&link, c"file").left();
        assert!(left.unwrap().starts_with(link.to_str().unwrap()));
        remove_all(&link).unwrap();
        assert!(!link.is_symlink());
        assert!(file.exists());
        remove_all(&file).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn what_is_kept_is_the_entry_of_the_directory_itself() {
        let home = TempHome::new();
        let dir = home.path().join("dir");
        fs::create_dir_all(dir.join("sub")).unwrap();
        for file in ["mark", "other", "sub/mark"] {
            fs::write(dir.join(file), "x").unwrap();
        }
        set_mode(&dir, 0o500);

        let deletion = delete_others(&dir, c"mark");

        assert_eq!((deletion.removed, deletion.left()), (3, None));
        let left = fs::read_dir(&dir).unwrap().flatten();
        let left: Vec<_> = left.map(|entry| entry.file_name()).collect();
        assert_eq!(left, ["mark"]);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_directory_is_not_empty_if_something_in_it_cannot_be_deleted() {
        // Nobody can delete anything there, also not the superuser.
        let dir = Path::new("/proc/self/ns");
        let opened = openat(CWD, dir, NO_LINK, Mode::empty()).unwrap();
        let mut deletion = Deletion::default();

        assert!(!deletion.empty(&opened, dir, None).unwrap());

        assert_eq!(deletion.removed, 0);
        assert!(deletion.left().unwrap().starts_with("/proc/self/ns/"));
    }

    #[test]
    fn a_file_in_place_of_a_directory_on_the_way_is_an_error() {
        let home = TempHome::new();
        fs::write(home.path().join("file"), "x").unwrap();
        let error = remove_all(&home.path().join("file/inner")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotADirectory);
    }

    #[test]
    fn the_space_that_came_free_is_that_of_the_files_without_another_link() {
        let home = TempHome::new();
        let on_disk = |path: &Path| fs::metadata(path).unwrap().blocks() * 512;
        let write = |path: &Path, size: usize| {
            fs::write(path, vec![7; size]).unwrap();
            // Some systems choose the blocks only then.
            fs::File::open(path).unwrap().sync_all().unwrap();
            on_disk(path)
        };
        let dir = home.path().join("dir");
        fs::create_dir_all(dir.join("sub")).unwrap();
        let alone = write(&dir.join("sub/alone"), 100_000);
        let twice = write(&dir.join("twice"), 200_000);
        fs::hard_link(dir.join("twice"), dir.join("sub/twice")).unwrap();
        write(&dir.join("elsewhere"), 400_000);
        fs::hard_link(dir.join("elsewhere"), home.path().join("kept")).unwrap();
        assert!(alone >= 100_000 && twice >= 200_000);
        let dirs = on_disk(&dir) + on_disk(&dir.join("sub"));

        let mut deletion = Deletion::default();
        deletion.delete(&dir);

        assert_eq!(deletion.removed, 6);
        assert_eq!(deletion.freed, alone + twice + dirs);
    }

    #[test]
    fn the_first_files_that_are_left_are_named_and_the_others_counted() {
        let mut deletion = Deletion::default();
        assert_eq!(deletion.left(), None);
        let named = |number| format!("/dev/null/{number}?: Not a directory (os error 20)");
        let mut expected = Vec::new();
        for number in 1..=5 {
            // Nothing can be below a file.
            deletion.delete(Path::new(&format!("/dev/null/{number}\n")));
            expected.truncate(3);
            expected.push(match number {
                1..=3 => named(number),
                _ => format!("and {} more", number - 3),
            });
            assert_eq!(deletion.left().unwrap(), expected.join(", "));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_that_cannot_be_deleted_keeps_only_the_directories_above_it() {
        let home = TempHome::new();
        let dir = home.path().join("dir");
        for file in ["a/1", "a/b/locked", "a/b/x", "c/2", "z"] {
            let file = dir.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "x").unwrap();
        }
        let file = dir.join("a/b/locked");
        let locked = nook_test_support::Locked::new(&dir, &file);

        let mut deletion = Deletion::default();
        deletion.delete(&dir);

        let why = "Operation not permitted (os error 1)";
        assert_eq!(
            deletion.left().unwrap(),
            format!("{}: {why}", file.display())
        );
        assert_eq!(deletion.removed, 5);
        for (dir, left) in [(dir.clone(), "a"), (dir.join("a/b"), "locked")] {
            let entries = fs::read_dir(dir).unwrap().flatten();
            let names: Vec<_> = entries.map(|entry| entry.file_name()).collect();
            assert_eq!(names, [left]);
        }
        assert_eq!(remove_all(&dir).unwrap_err().to_string(), why);

        drop(locked);
        remove_all(&dir).unwrap();
        assert!(!dir.exists());
    }
}
