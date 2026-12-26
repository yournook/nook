//! What Nook has moved out of a worktree, until it is deleted.
//!
//! Nook decides whether something can be deleted when nobody can change it in the worktree any
//! more, so after it was moved. It can be killed before that, or find that it is needed and not be
//! able to move it back. So the name of each thing in a [`Trash`] says whether it is cleared, and
//! nothing else is ever deleted. It moves to a [place](kept_beside) that Nook does not touch again,
//! and the person is told of it.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fs::{AtFlags, FileType, Mode, mkdirat, open, openat, renameat, statat};
use rustix::io::Errno;

use crate::Error;
use crate::delete::{Deletion, NO_LINK, make_writable, names_in};
use crate::private;

/// How the name of each [`Trash`] begins.
const TRASH: &str = ".nook-reclaimed";

/// How the name of something in a [`Trash`] ends that can be deleted.
const CLEARED: &str = ".cleared";

/// How the name of something in a [`Trash`] ends that has to stay and could not be moved away, so
/// that the details of the task can name it. Without this, somebody may still decide about it.
const STUCK: &str = ".stuck";

/// Where output is moved to, so that it is out of the worktree at once and deleted later.
#[derive(Debug)]
pub(crate) struct Trash {
    /// The directory for the temporary files of the task.
    parent: OwnedFd,
    name: CString,
    path: PathBuf,
    handle: OwnedFd,
    /// Where goes what has to stay.
    kept: PathBuf,
    moved: usize,
}

impl Trash {
    /// Makes an empty one in `parent`, the directory for the temporary files of the task, so
    /// that it goes with the task if Nook is killed. What is cleared in an earlier one is deleted.
    /// That one may still be doing so itself, so each has a name of its own.
    ///
    /// The caller holds the [`ProjectLock`](crate::lock::ProjectLock) from here until it has
    /// decided about the last thing that it [takes](Self::take), so nobody else decides about it.
    pub(crate) fn new(parent: &Path) -> Result<Self, Error> {
        static MADE: AtomicU64 = AtomicU64::new(0);

        let failed = |error: Errno| {
            let what = format!("could not prepare a directory in {}", parent.display());
            Error::failed(what, io::Error::from(error))
        };
        let mut deletion = Deletion::default();
        // What is stuck there does not matter to a new one.
        settle_all(parent, &mut deletion).map_err(failed)?;
        fail_if_left(&deletion)?;
        let opened = open(parent, NO_LINK, Mode::empty()).map_err(failed)?;
        let name = loop {
            // An earlier daemon has counted from 0 too.
            let name = format!("{TRASH}-{}", MADE.fetch_add(1, Ordering::Relaxed));
            match mkdirat(&opened, &*name, Mode::RWXU) {
                Err(Errno::EXIST) => {}
                made => break made.map(|()| name).map_err(failed)?,
            }
        };
        Ok(Self {
            handle: openat(&opened, &*name, NO_LINK, Mode::empty()).map_err(failed)?,
            path: parent.join(&name),
            name: CString::new(name).expect("it has a number and no NUL"),
            parent: opened,
            kept: kept_beside(parent),
            moved: 0,
        })
    }

    /// Whether `parent` has something from an earlier one, because Nook was killed or could not
    /// delete or move it.
    pub(crate) fn is_left(parent: &Path) -> bool {
        let opened = open(parent, NO_LINK, Mode::empty());
        opened
            .and_then(|parent| left_in(&parent))
            .is_ok_and(|left| !left.is_empty())
    }

    /// Moves `name` out of the directory `from`, and returns its place here. Until it is
    /// [cleared](Self::clear), it counts as needed.
    pub(crate) fn take(&mut self, from: &OwnedFd, name: &OsStr) -> Result<String, Errno> {
        let place = self.moved.to_string();
        let out = || renameat(from, name, &self.handle, &*place);
        // A read-only directory cannot get into another one.
        out().or_else(|_| make_writable(from, name).and_then(|()| out()))?;
        self.moved += 1;
        Ok(place)
    }

    /// Opens the directory at `place`.
    pub(crate) fn open(&self, place: &str) -> Result<OwnedFd, Errno> {
        openat(&self.handle, place, NO_LINK, Mode::empty())
    }

    /// Says that nobody needs what is at `place`.
    pub(crate) fn clear(&self, place: &str) -> Result<(), Errno> {
        let cleared = format!("{place}{CLEARED}");
        renameat(&self.handle, place, &self.handle, &*cleared)
    }

    /// Moves what is at `place` back to `name` in the directory `to`. If something has made a new
    /// one there meanwhile, both stay, under different names. Returns the name that it has now.
    pub(crate) fn give_back(
        &self,
        place: &str,
        to: &OwnedFd,
        name: &OsStr,
    ) -> Result<OsString, Errno> {
        let back = |name: OsString| renameat(&self.handle, place, to, &*name).map(|()| name);
        back(name.to_owned()).or_else(|_| {
            let mut other = name.to_owned();
            other.push(".nook-kept");
            back(other)
        })
    }

    /// Moves what is at `place` to where Nook never deletes it, and returns where it is now. If that
    /// fails, it is still here, and is tried again as long as this is there.
    pub(crate) fn keep(&self, place: &str) -> PathBuf {
        let name = CString::new(place).expect("it is a number");
        keep(&self.handle, &name, &self.kept).unwrap_or_else(|error| {
            let is_named = mark_stuck(&self.handle, &name);
            let place = self.path.join(is_named.as_deref().unwrap_or(place));
            warn_of_stuck(&place, error);
            place
        })
    }

    /// Deletes what is cleared, and never anything else. This can take some seconds, so it needs
    /// no lock: whoever has the lock meanwhile is the only one to move what is not cleared.
    pub(crate) fn delete(self) -> Result<(), Error> {
        let mut deletion = Deletion::default();
        let failed = |error: Errno| {
            let what = format!("could not delete {}", self.path.display());
            Error::failed(what, io::Error::from(error))
        };
        let stay = |_: &OwnedFd, _: &CStr| Ok(false);
        empty(&self.parent, &self.name, &self.path, stay, &mut deletion).map_err(failed)?;
        fail_if_left(&deletion)
    }
}

fn fail_if_left(deletion: &Deletion) -> Result<(), Error> {
    deletion.left().map_or(Ok(()), |left| {
        Err(Error::other(format!("could not delete {left}")))
    })
}

fn warn_of_stuck(path: &Path, error: Errno) {
    tracing::warn!(
        %error,
        "Nook could not move {} to where it stays, and it does not delete it",
        path.display()
    );
}

/// The directory for what Nook has moved out of the worktree of a task and does not delete, each
/// under a number. `own` is that for the temporary files of the task. It is next to that one, so
/// that it is on the same disk and nothing deletes it with the task.
fn kept_beside(own: &Path) -> PathBuf {
    own.with_added_extension("kept")
}

/// What is [kept beside](kept_beside) `own` and what a person has not moved away or deleted yet.
/// If nobody can tell, it is the whole directory.
pub(super) fn all_kept(own: &Path) -> Vec<PathBuf> {
    let kept = kept_beside(own);
    let entries = match fs::read_dir(&kept) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
        entries => entries,
    };
    let names = entries.and_then(|entries| {
        let names = entries.map(|entry| Ok(entry?.file_name()));
        names.collect::<io::Result<Vec<_>>>()
    });
    let Ok(names) = names else {
        return vec![kept];
    };
    // The Finder of macOS leaves a file of its own in each directory that somebody opens.
    let numbers = names.iter().filter_map(|name| name.to_str()?.parse().ok());
    let mut numbers: Vec<u64> = numbers.collect();
    numbers.sort_unstable();
    let numbers = numbers.iter();
    numbers
        .map(|number| kept.join(number.to_string()))
        .collect()
}

/// Deletes what is cleared in every [`Trash`] in `parent`, and moves the rest to where it stays.
/// Returns the names of those that still have something that cannot be deleted, with the reasons.
///
/// The caller holds the [`ProjectLock`](crate::lock::ProjectLock), so nobody still decides about
/// something.
pub(super) fn settle_all(
    parent: &Path,
    deletion: &mut Deletion,
) -> Result<Vec<(CString, Errno)>, Errno> {
    let kept = kept_beside(parent);
    let opened = open(parent, NO_LINK, Mode::empty())?;
    let mut stuck = Vec::new();
    for name in left_in(&opened)? {
        let path = parent.join(OsStr::from_bytes(name.to_bytes()));
        let away = |trash: &OwnedFd, entry: &CStr| {
            let moved = keep(trash, entry, &kept).map(|_| true);
            moved.inspect_err(|_| {
                mark_stuck(trash, entry);
            })
        };
        if let Err(error) = empty(&opened, &name, &path, away, deletion) {
            warn_of_stuck(&path, error);
            stuck.push((name, error));
        }
    }
    Ok(stuck)
}

/// Deletes what is cleared in the [`Trash`] at `path`, which is `name` in `parent`, and calls
/// `move_away` for the rest, which says whether it did. The trash goes too if nothing stays in it.
/// Fails with the first error, after it has tried everything.
fn empty(
    parent: &OwnedFd,
    name: &CStr,
    path: &Path,
    move_away: impl Fn(&OwnedFd, &CStr) -> Result<bool, Errno>,
    deletion: &mut Deletion,
) -> Result<(), Errno> {
    let opened = make_writable(parent, name)
        .and_then(|()| openat(parent, name, NO_LINK, Mode::empty()))
        .and_then(|trash| Ok((names_in(&trash)?, trash)));
    let (entries, trash) = match opened {
        // Whoever made it has just deleted it.
        Err(Errno::NOENT) => return Ok(()),
        opened => opened?,
    };
    let mut are_away = Ok(true);
    for entry in entries {
        if entry.to_bytes().ends_with(CLEARED.as_bytes()) {
            let path = path.join(OsStr::from_bytes(entry.to_bytes()));
            deletion.remove(&trash, &*entry, &path);
        } else {
            let is_away = move_away(&trash, &entry);
            are_away = are_away.and_then(|before| Ok(is_away? && before));
        }
    }
    if are_away? && deletion.left().is_none() {
        deletion.remove(parent, name, path);
    }
    Ok(())
}

/// Moves `name` out of the directory `from` to a free number in `kept`. Returns where it is.
fn keep(from: &OwnedFd, name: &CStr, kept: &Path) -> Result<PathBuf, Errno> {
    private::create_dir(kept).map_err(|error| Errno::from_io_error(&error).unwrap_or(Errno::IO))?;
    let opened = open(kept, NO_LINK, Mode::empty())?;
    // A read-only directory cannot get into another one. Anything else can as it is.
    let _ = make_writable(from, name);
    let is_free = |number: &String| statat(&opened, &**number, AtFlags::SYMLINK_NOFOLLOW).is_err();
    let mut numbers = (1_u64..).map(|number| number.to_string());
    let number = numbers.find(is_free).expect("there is always another one");
    renameat(from, name, &opened, &*number)?;
    let place = kept.join(number);
    tracing::warn!(
        "Nook does not delete {}, which it has moved out of a worktree, because it cannot tell \
         whether somebody needs it; move what you need to another place, and delete the rest",
        place.display()
    );
    Ok(place)
}

/// Marks `name` in the [`Trash`] `trash` as [`STUCK`], and returns its new name. A full disk does
/// not prevent this. If something else does, the closing of the task still names the trash.
fn mark_stuck(trash: &OwnedFd, name: &CStr) -> Option<String> {
    let name = name.to_str().ok()?;
    if name.ends_with(STUCK) {
        return Some(name.to_owned());
    }
    let marked = format!("{name}{STUCK}");
    renameat(trash, name, trash, &*marked).ok()?;
    Some(marked)
}

/// What is [marked](mark_stuck) in every [`Trash`] in `parent`. Nook opens each of them again when
/// the task closes, and says then what it cannot read.
pub(super) fn all_stuck(parent: &Path) -> Vec<PathBuf> {
    let opened = open(parent, NO_LINK, Mode::empty());
    let Ok((opened, left)) = opened.and_then(|it| left_in(&it).map(|left| (it, left))) else {
        return Vec::new();
    };
    let mut stuck = Vec::new();
    for trash in left {
        let inside = openat(&opened, &*trash, NO_LINK, Mode::empty());
        let entries = inside.and_then(|inside| names_in(&inside));
        let entries = entries.unwrap_or_default().into_iter();
        let marked = entries.filter(|name| name.to_bytes().ends_with(STUCK.as_bytes()));
        let trash = parent.join(OsStr::from_bytes(trash.to_bytes()));
        stuck.extend(marked.map(|name| trash.join(OsStr::from_bytes(name.to_bytes()))));
    }
    stuck.sort_unstable();
    stuck
}

/// The name of every [`Trash`] in `parent`. A program of the task can have made something else with
/// such a name, such as a link to a directory of the user, which is none.
fn left_in(parent: &OwnedFd) -> Result<Vec<CString>, Errno> {
    let mut names = names_in(parent)?;
    names.retain(|name| {
        // What cannot be looked up can be one.
        let is_other = || {
            let found = statat(parent, &**name, AtFlags::SYMLINK_NOFOLLOW);
            found.is_ok_and(|it| FileType::from_raw_mode(it.st_mode) != FileType::Directory)
        };
        name.to_bytes().starts_with(TRASH.as_bytes()) && !is_other()
    });
    Ok(names)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use nook_test_support::TempHome;

    use super::*;

    /// The directory `7` for the temporary files of a task, in a home of its own.
    struct Own(TempHome);

    impl Own {
        fn new() -> Self {
            let own = Self(TempHome::new());
            fs::create_dir(own.path("7")).unwrap();
            own
        }

        fn path(&self, path: &str) -> PathBuf {
            self.0.path().join(path)
        }

        /// Makes a file with everything above it.
        fn write(&self, path: &str) {
            let path = self.path(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }

        fn has(&self, path: &str) -> bool {
            fs::symlink_metadata(self.path(path)).is_ok()
        }

        fn trash(&self) -> Trash {
            Trash::new(&self.path("7")).unwrap()
        }

        fn is_left(&self) -> bool {
            Trash::is_left(&self.path("7"))
        }

        fn kept(&self) -> Vec<PathBuf> {
            all_kept(&self.path("7"))
        }

        /// Moves the directory `name`, with a file in it, to `trash`.
        fn take(&self, trash: &mut Trash, name: &str) -> String {
            self.write(&format!("{name}/file"));
            let from = open(self.0.path(), NO_LINK, Mode::empty()).unwrap();
            trash.take(&from, OsStr::new(name)).unwrap()
        }
    }

    /// As a daemon leaves it that is killed.
    #[test]
    fn the_next_one_deletes_what_is_cleared_and_keeps_the_rest_for_good() {
        let own = Own::new();
        own.write("7/.nook-reclaimed-a/0.cleared/file");
        own.write("7/.nook-reclaimed-a/1/file");
        own.write("7/.nook-reclaimed-b/0/again");
        own.write("7/other");
        assert!(own.is_left());
        let read_only = fs::Permissions::from_mode(0o500);
        fs::set_permissions(own.path("7/.nook-reclaimed-b/0"), read_only).unwrap();

        own.trash().delete().unwrap();

        assert!(!own.is_left() && own.has("7/other"));
        assert_eq!(own.kept(), [own.path("7.kept/1"), own.path("7.kept/2")]);
        let files = ["1/file", "2/file", "1/again", "2/again"];
        let files = files.map(|file| own.has(&format!("7.kept/{file}")));
        assert_eq!(files.iter().filter(|&&has| has).count(), 2, "{files:?}");
        own.trash().delete().unwrap();
        assert_eq!(own.kept().len(), 2);
    }

    #[test]
    fn a_removal_deletes_only_what_it_has_cleared() {
        let own = Own::new();
        let mut trash = own.trash();
        let [cleared, needed] = ["out", "deps"].map(|name| own.take(&mut trash, name));
        assert!(!own.has("out") && !own.has("deps"));
        trash.clear(&cleared).unwrap();
        assert!(trash.open(&needed).is_ok());
        assert_eq!(trash.open(&cleared).unwrap_err(), Errno::NOENT);

        // Another one can have the lock by now, so this one does not move the rest.
        let place = trash.path.join(needed);
        trash.delete().unwrap();
        let of_it = fs::read_dir(place.parent().unwrap()).unwrap();
        assert_eq!(of_it.count(), 1, "the other is gone");
        assert!(own.is_left() && place.join("file").exists());
        assert_eq!(own.kept(), Vec::<PathBuf>::new());

        own.trash().delete().unwrap();
        assert!(!own.is_left() && own.has("7.kept/1/file"));
    }

    #[test]
    fn a_removal_that_cannot_look_into_its_trash_says_so() {
        let own = Own::new();
        let trash = own.trash();
        let path = trash.path.clone();
        fs::remove_dir(&path).unwrap();
        fs::write(&path, "x").unwrap();
        let error = trash.delete().unwrap_err().to_string();
        let expected = format!("could not delete {}", path.display());
        assert!(error.starts_with(&expected), "{error}");
        assert!(path.exists());
    }

    #[test]
    fn what_cannot_be_moved_to_where_it_stays_is_not_deleted_either() {
        let own = Own::new();
        own.write("7.kept");
        let mut trash = own.trash();
        let [cleared, needed] = ["out", "deps"].map(|name| own.take(&mut trash, name));
        trash.clear(&cleared).unwrap();
        let stuck = || all_stuck(&own.path("7"));
        assert_eq!(stuck(), Vec::<PathBuf>::new(), "nobody has decided yet");
        let place = trash.keep(&needed);
        assert!(place.join("file").exists(), "{place:?}");
        assert_eq!(stuck(), [&*place]);
        // Nobody decided about this one either.
        own.write("7/.nook-reclaimed-z/5/file");

        trash.delete().unwrap();
        // The next one can still be used.
        own.trash().delete().unwrap();

        assert!(place.join("file").exists());
        assert!(own.is_left());
        let other = own.path("7/.nook-reclaimed-z/5.stuck");
        assert_eq!(stuck(), [&*place, &*other]);
        let trash = place.parent().unwrap();
        assert_eq!(fs::read_dir(trash).unwrap().count(), 1, "the other is gone");

        fs::remove_file(own.path("7.kept")).unwrap();
        own.trash().delete().unwrap();
        assert!(!own.is_left() && own.has("7.kept/1/file") && own.has("7.kept/2/file"));
        assert_eq!(stuck(), Vec::<PathBuf>::new());
    }

    /// A program of the task can write in the directory.
    #[test]
    fn what_only_has_the_name_of_a_trash_is_none() {
        let own = Own::new();
        own.write("mine/0/file");
        own.write("mine/1.cleared/file");
        own.write("7/.nook-reclaimed-file");
        symlink(own.path("mine"), own.path("7/.nook-reclaimed-link")).unwrap();
        own.write("7/other/0/file");
        assert!(!own.is_left());

        own.trash().delete().unwrap();

        assert!(own.has("mine/0/file") && own.has("mine/1.cleared/file"));
        assert!(own.has("7/other/0/file"));
        assert_eq!(own.kept(), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_new_one_takes_a_name_that_is_free() {
        let own = Own::new();
        let first = own.trash();
        let (_, number) = first.path.to_str().unwrap().rsplit_once('-').unwrap();
        let number: u64 = number.parse().unwrap();
        for number in number + 1..number + 50 {
            own.write(&format!("7/{TRASH}-{number}"));
        }
        assert!(own.trash().path.is_dir());
        let nowhere = Trash::new(&own.path("none")).unwrap_err().to_string();
        assert!(
            nowhere.contains("could not prepare a directory in"),
            "{nowhere}"
        );
    }

    /// Whoever made it does not hold the lock any more while it deletes.
    #[test]
    fn one_that_is_gone_meanwhile_is_not_stuck() {
        let own = Own::new();
        let parent = open(own.path("7"), NO_LINK, Mode::empty()).unwrap();
        let empty = |name: &CStr| {
            let path = own.path("7").join(name.to_str().unwrap());
            let mut deletion = Deletion::default();
            empty(&parent, name, &path, |_, _| Ok(true), &mut deletion)
        };
        assert_eq!(empty(c".nook-reclaimed-0"), Ok(()));
        own.write("7/file");
        empty(c"file").unwrap_err();
    }

    #[test]
    fn a_person_finds_what_is_kept_until_it_is_gone() {
        let own = Own::new();
        assert_eq!(own.kept(), Vec::<PathBuf>::new());
        for name in ["10", "2", ".DS_Store"] {
            own.write(&format!("7.kept/{name}/file"));
        }
        assert_eq!(own.kept(), [own.path("7.kept/2"), own.path("7.kept/10")]);
        fs::remove_dir_all(own.path("7.kept/2")).unwrap();
        assert_eq!(own.kept(), [own.path("7.kept/10")]);

        // Nobody can tell what is there.
        fs::remove_dir_all(own.path("7.kept")).unwrap();
        own.write("7.kept");
        assert_eq!(own.kept(), [own.path("7.kept")]);
    }

    #[test]
    fn what_could_not_be_deleted_is_an_error() {
        let mut deletion = Deletion::default();
        fail_if_left(&deletion).unwrap();
        deletion.keep(Path::new("/t/file"), Errno::PERM);
        let error = fail_if_left(&deletion).unwrap_err().to_string();
        assert!(error.starts_with("could not delete /t/file: "), "{error}");
    }
}
