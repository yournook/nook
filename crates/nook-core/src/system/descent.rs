//! The way down into directories that a task can have made as deep as it likes.
//!
//! The daemon can have only some files open, 256 on macOS, and needs them for all projects. So only
//! the last directories of the way stay open. One further up is opened again on the way back, and
//! has to be the same one as before.

use std::collections::VecDeque;
use std::ffi::{CStr, CString};
use std::os::fd::{AsFd, OwnedFd};

use rustix::fs::{Mode, fstat, openat};
use rustix::io::Errno;

use crate::system::delete::NO_LINK;

/// How many directories stay open. Hardly any project is deeper.
const OPEN: usize = 32;

/// Tells a directory from another one that takes its place: its device and its number.
type Identity = (i128, u64);

fn identity(dir: impl AsFd) -> Result<Identity, Errno> {
    let stat = fstat(dir)?;
    Ok((i128::from(stat.st_dev), stat.st_ino))
}

/// Opens `name` in `parent`, which was `before`. It fails with `STALE` if it is another one or gone.
fn open_again(parent: &OwnedFd, name: &CStr, before: Identity) -> Result<OwnedFd, Errno> {
    match openat(parent, name, NO_LINK, Mode::empty()) {
        Ok(dir) if identity(&dir)? == before => Ok(dir),
        Ok(_) | Err(Errno::NOENT) => Err(Errno::STALE),
        Err(error) => Err(error),
    }
}

/// The way from the directory `top` down to another one in it, or to `top` itself.
pub(crate) struct Descent<'a> {
    top: &'a OwnedFd,
    names: Vec<(CString, Identity)>,
    /// The last directories of the way, the deepest one last. Empty if that is `top`, or if it has
    /// to be opened again.
    open: VecDeque<OwnedFd>,
}

impl<'a> Descent<'a> {
    pub(crate) fn new(top: &'a OwnedFd) -> Self {
        Self {
            top,
            names: Vec::new(),
            open: VecDeque::new(),
        }
    }

    /// The directory that the way leads to. It fails if that cannot be opened again, with `STALE`
    /// if one on the way is gone or another one has its name.
    pub(crate) fn here(&mut self) -> Result<&OwnedFd, Errno> {
        if self.open.is_empty() {
            let mut open = VecDeque::new();
            for (name, before) in &self.names {
                let dir = open_again(open.back().unwrap_or(self.top), name, *before)?;
                push(&mut open, dir);
            }
            self.open = open;
        }
        Ok(self.open.back().unwrap_or(self.top))
    }

    /// Goes on into `dir`, which is `name` in the directory that the way leads to.
    pub(crate) fn enter(&mut self, name: &CStr, dir: OwnedFd) -> Result<(), Errno> {
        self.names.push((name.to_owned(), identity(&dir)?));
        push(&mut self.open, dir);
        Ok(())
    }

    /// Goes back to the directory before. Returns the name of the one that it leaves, or `None` at
    /// the top.
    pub(crate) fn leave(&mut self) -> Option<CString> {
        let left = self.open.pop_back();
        let (name, _) = self.names.pop()?;
        if self.open.is_empty()
            && let Some((left, (_, before))) = left.zip(self.names.last())
        {
            // From the top it would be a long way. That is left for one that somebody has moved.
            self.open.extend(open_again(&left, c"..", *before));
        }
        Some(name)
    }
}

/// Adds `dir` to those that are `open`, and closes the first one if they are too many.
fn push(open: &mut VecDeque<OwnedFd>, dir: OwnedFd) {
    if open.len() == OPEN {
        open.pop_front();
    }
    open.push_back(dir);
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;
    use std::path::Path;

    use nook_test_support::TempHome;
    use rustix::fs::{CWD, mkdirat};

    use super::*;

    /// The name of each directory of [`make_deep`].
    const DEEP: &CStr = c"a-rather-long-name";

    /// So many levels that the daemon cannot have all of them open, and that no system looks up
    /// their path.
    pub(crate) const LEVELS: usize = 300;

    /// Makes [`LEVELS`] directories in `dir`, each in the one before, and returns the deepest one.
    pub(crate) fn make_deep(dir: &Path) -> OwnedFd {
        let mut last = open(dir);
        for _ in 0..LEVELS {
            mkdirat(&last, DEEP, Mode::RWXU).unwrap();
            last = openat(&last, DEEP, NO_LINK, Mode::empty()).unwrap();
        }
        last
    }

    fn open(dir: &Path) -> OwnedFd {
        openat(CWD, dir, NO_LINK, Mode::empty()).unwrap()
    }

    fn go_down(way: &mut Descent<'_>) {
        let dir = openat(way.here().unwrap(), DEEP, NO_LINK, Mode::empty()).unwrap();
        way.enter(DEEP, dir).unwrap();
        assert!(way.open.len() <= OPEN);
    }

    #[test]
    fn the_way_back_is_the_way_down_and_few_directories_are_open() {
        let home = TempHome::new();
        let dir = home.path().join("dir");
        fs::create_dir(&dir).unwrap();
        make_deep(&dir);
        let top = open(&dir);
        let mut way = Descent::new(&top);
        let mut met = vec![identity(way.here().unwrap()).unwrap()];
        for _ in 0..3 * OPEN {
            go_down(&mut way);
            met.push(identity(way.here().unwrap()).unwrap());
        }
        assert_eq!(way.open.len(), OPEN);
        while let Some(before) = met.pop() {
            // Each one is open already, so nobody takes the long way from the top.
            assert_eq!(way.open.is_empty(), met.is_empty());
            assert_eq!(identity(way.here().unwrap()).unwrap(), before);
            let left = way.leave();
            assert_eq!(left.as_deref(), (!met.is_empty()).then_some(DEEP));
        }
        crate::system::delete::remove_all(&dir).unwrap();
    }

    #[test]
    fn another_directory_is_not_taken_for_the_one_before() {
        let home = TempHome::new();
        let first = home.path().join(DEEP.to_str().unwrap());
        let second = first.join(DEEP.to_str().unwrap());
        let mut path = first.clone();
        for _ in 1..OPEN + 2 {
            path.push(DEEP.to_str().unwrap());
        }
        fs::create_dir_all(path).unwrap();
        let top = open(home.path());
        let mut way = Descent::new(&top);
        for _ in 0..OPEN + 2 {
            go_down(&mut way);
        }
        // Only these two are not open now. The second one is somewhere else, and the first one is
        // found from the top.
        let before = [&first, &second].map(|dir| identity(open(dir)).unwrap());
        fs::rename(&second, home.path().join("moved")).unwrap();
        for _ in 0..OPEN {
            way.leave();
        }
        assert_eq!(identity(way.here().unwrap()).unwrap(), before[1]);
        way.leave();
        assert_eq!(identity(way.here().unwrap()).unwrap(), before[0]);

        way.open.clear();
        fs::rename(&first, home.path().join("gone")).unwrap();
        assert_eq!(way.here().unwrap_err(), Errno::STALE);
        fs::write(&first, "").unwrap();
        assert_eq!(way.here().unwrap_err(), Errno::NOTDIR);
        fs::remove_file(&first).unwrap();
        fs::create_dir(&first).unwrap();
        assert_eq!(way.here().unwrap_err(), Errno::STALE);
        way.leave();
        assert!(way.here().is_ok(), "the top is always there");
        assert_eq!(way.leave(), None);
    }
}
