//! Deleting a directory that a program of a task has filled.
//!
//! Such a program can leave directories that it made read-only, as Go does with its modules, and
//! links to anywhere. So each directory is opened from the one that has it, without following a
//! link, and gets the permission to be emptied first.

use std::ffi::CStr;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::path::Path;

use rustix::fs::{AtFlags, CWD, Dir, Mode, OFlags, openat, unlinkat};
use rustix::io::Errno;
use rustix::path::Arg;

/// How a directory is opened, so that a link in its place is an error.
pub(crate) const NO_LINK: OFlags = OFlags::DIRECTORY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// Deletes `path`, if it is there, with everything in it. A link is deleted itself, also if it
/// takes the place of a directory meanwhile.
pub(crate) fn remove_all(path: &Path) -> io::Result<()> {
    Ok(remove(CWD, path)?)
}

/// Deletes everything in the directory `dir` except the entry `kept`.
pub(crate) fn remove_others(dir: &Path, kept: &CStr) -> io::Result<()> {
    make_writable(CWD, dir)?;
    let dir = openat(CWD, dir, NO_LINK, Mode::empty())?;
    Ok(empty(&dir, Some(kept))?)
}

fn remove(parent: impl AsFd, name: impl Arg + Copy) -> Result<(), Errno> {
    match unlinkat(&parent, name, AtFlags::empty()) {
        // It is a directory. Linux says the first, and macOS the second.
        Err(Errno::ISDIR | Errno::PERM) => {}
        done => return or_gone(done),
    }
    let removed = make_writable(&parent, name)
        .and_then(|()| openat(&parent, name, NO_LINK, Mode::empty()))
        .and_then(|dir| empty(&dir, None))
        .and_then(|()| unlinkat(&parent, name, AtFlags::REMOVEDIR));
    or_gone(removed)
}

/// `done`, but what somebody else has deleted meanwhile is no error.
fn or_gone(done: Result<(), Errno>) -> Result<(), Errno> {
    match done {
        Err(Errno::NOENT) => Ok(()),
        done => done,
    }
}

fn empty(dir: &OwnedFd, kept: Option<&CStr>) -> Result<(), Errno> {
    for name in names_in(dir)? {
        if Some(&*name) != kept {
            remove(dir, &*name)?;
        }
    }
    Ok(())
}

/// The names in `dir`, read before anything there changes.
fn names_in(dir: &OwnedFd) -> Result<Vec<std::ffi::CString>, Errno> {
    let names = Dir::read_from(dir)?.map(|entry| Ok(entry?.file_name().to_owned()));
    let mut names: Vec<_> = names.collect::<Result<_, Errno>>()?;
    names.retain(|name| ![c".", c".."].contains(&&**name));
    Ok(names)
}

/// Lets the user list and change the directory `name` in `parent`. It never does that to what a
/// link leads to.
#[cfg(target_os = "linux")]
pub(crate) fn make_writable(parent: impl AsFd, name: impl Arg) -> Result<(), Errno> {
    use std::os::fd::AsRawFd as _;

    // Linux cannot change the mode of a path without following a link. This opens the
    // directory also without a permission for it, but only its name in `/proc` can be used then.
    let dir = openat(parent, name, NO_LINK | OFlags::PATH, Mode::empty())?;
    let name = format!("/proc/self/fd/{}", dir.as_raw_fd());
    rustix::fs::chmod(name, Mode::RWXU)
}

/// Lets the user list and change the directory `name` in `parent`. It never does that to what a
/// link leads to.
#[cfg(not(target_os = "linux"))]
pub(crate) fn make_writable(parent: impl AsFd, name: impl Arg) -> Result<(), Errno> {
    rustix::fs::chmodat(parent, name, Mode::RWXU, AtFlags::SYMLINK_NOFOLLOW)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use nook_test_support::TempHome;

    use super::*;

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

    #[test]
    fn a_link_and_a_file_go_themselves() {
        let home = TempHome::new();
        let file = home.path().join("file");
        let link = home.path().join("link");
        fs::write(&file, "x").unwrap();
        symlink(home.path(), &link).unwrap();

        remove_others(&link, c"file").expect_err("it is no directory");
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

        remove_others(&dir, c"mark").unwrap();

        let left = fs::read_dir(&dir).unwrap().flatten();
        let left: Vec<_> = left.map(|entry| entry.file_name()).collect();
        assert_eq!(left, ["mark"]);
    }

    #[test]
    fn a_file_in_place_of_a_directory_on_the_way_is_an_error() {
        let home = TempHome::new();
        fs::write(home.path().join("file"), "x").unwrap();
        let error = remove_all(&home.path().join("file/inner")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotADirectory);
    }
}
