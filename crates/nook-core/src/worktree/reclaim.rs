//! Taking build output out of the worktree of a task that is over, before the worktree goes.
//!
//! The agent, a process that it left, and the user can change the worktree at any time. So a
//! directory is looked up without following a link, is moved out by its handle, and goes back if
//! Git then sees any difference. Only what was moved out is deleted.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, Dir, Mode, OFlags, open, openat, renameat, statat};
use rustix::io::Errno;

use crate::Error;
use crate::git::{STATUS, git};
use crate::prepared::normalized;
use crate::task_dir::remove_all;

/// How a directory is opened, so that a link in its place is an error.
const NO_LINK: OFlags = OFlags::DIRECTORY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// A directory with nothing but output that Git ignores.
#[derive(Debug)]
pub(crate) struct Output<'a> {
    worktree: &'a Path,
    /// The directory that has it.
    parent: OwnedFd,
    name: OsString,
    /// What Git said about the worktree when this was looked up.
    status: Vec<String>,
}

/// Where output is moved to, so that it is out of the worktree at once and deleted later.
#[derive(Debug)]
pub(crate) struct Trash {
    dir: PathBuf,
    handle: OwnedFd,
    moved: usize,
}

impl<'a> Output<'a> {
    /// Looks up `dir` in `worktree`. Returns `None` if there is no such directory or if it has
    /// to stay: it is or is in a link, it has a file that Git tracks or does not ignore, it is
    /// of another repository, or it has to do with one of the paths `kept`, which Nook put
    /// there and which nothing makes again.
    ///
    /// # Errors
    ///
    /// Fails if the worktree cannot be read or git fails.
    pub(crate) fn find(
        worktree: &'a Path,
        dir: &Path,
        kept: &[PathBuf],
    ) -> Result<Option<Self>, Error> {
        let dir = &*normalized(dir);
        let is_kept = |path: &PathBuf| path.starts_with(dir) || dir.starts_with(path);
        if kept.iter().any(is_kept) {
            return Ok(None);
        }
        let failed = |error: Errno| {
            let what = format!("could not look up {} in the worktree", dir.display());
            Error::failed(what, io::Error::from(error))
        };
        let Some((parent, name)) = look_up(worktree, dir).map_err(failed)? else {
            return Ok(None);
        };
        // The entries of `nook.toml` are paths and no patterns.
        let list = ["--literal-pathspecs", "ls-files", "-z", "--cached"];
        let list = git(worktree, list).args(["--others", "--exclude-standard", "--"]);
        if !list.args([dir]).entries()?.is_empty() {
            return Ok(None);
        }
        Ok(Some(Self {
            worktree,
            parent,
            name,
            status: git(worktree, STATUS).entries()?,
        }))
    }

    /// Moves the directory to `trash`. Returns whether it is there. If Git sees a difference,
    /// something in it was not ignored or is tracked by now, and it goes back.
    ///
    /// # Errors
    ///
    /// Fails if the directory cannot be moved, or if git fails. It is in the worktree then.
    pub(crate) fn move_to(self, trash: &mut Trash) -> Result<bool, Error> {
        let Self {
            worktree,
            parent,
            name,
            status,
        } = self;
        let failed = |error: Errno| {
            let what = format!("could not move {} out of the worktree", name.display());
            Error::failed(what, io::Error::from(error))
        };
        let moved = trash.moved.to_string();
        renameat(&parent, &name, &trash.handle, &moved).map_err(failed)?;
        trash.moved += 1;
        let after = git(worktree, STATUS).entries();
        if after.as_ref().is_ok_and(|after| *after == status) {
            return Ok(true);
        }
        let back = |name: &OsString| renameat(&trash.handle, &moved, &parent, name);
        // Something can have made a new one meanwhile. Then both stay.
        back(&name)
            .or_else(|_| {
                let mut other = name.clone();
                other.push(".nook-kept");
                back(&other)
            })
            .map_err(failed)?;
        after.map(|_| false)
    }
}

/// The directory that has `dir`, opened, and the name of `dir` in it. `None` if a part of the
/// path is missing, is no directory but for example a link, or is a repository of its own.
fn look_up(worktree: &Path, dir: &Path) -> Result<Option<(OwnedFd, OsString)>, Errno> {
    let mut found = None;
    let mut parent = open(worktree, NO_LINK, Mode::empty())?;
    for name in dir {
        if let Some((_, inside)) = found.take() {
            parent = inside;
        }
        // Where the case of a name does not matter, Git would not find the files of `SRC`.
        let mut names = Dir::read_from(&parent)?;
        let is_there = names
            .any(|entry| entry.is_ok_and(|entry| entry.file_name().to_bytes() == name.as_bytes()));
        if !is_there {
            return Ok(None);
        }
        let inside = match openat(&parent, name, NO_LINK, Mode::empty()) {
            Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(None),
            opened => opened?,
        };
        if statat(&inside, ".git", AtFlags::SYMLINK_NOFOLLOW).is_ok() {
            return Ok(None);
        }
        found = Some((name.to_owned(), inside));
    }
    Ok(found.map(|(name, _)| (parent, name)))
}

impl Trash {
    /// Makes an empty one in `parent`, the directory for the temporary files of the task, so
    /// that it goes with the task if Nook is killed. What is there from an earlier one is
    /// deleted.
    pub(crate) fn new(parent: &Path) -> Result<Self, Error> {
        let dir = parent.join(".nook-reclaimed");
        let made = remove_all(&dir)
            .and_then(|()| fs::create_dir(&dir))
            .and_then(|()| Ok(open(&dir, NO_LINK, Mode::empty())?));
        match made {
            Ok(handle) => Ok(Self {
                dir,
                handle,
                moved: 0,
            }),
            Err(error) => Err(Error::failed(
                format!("could not prepare {}", dir.display()),
                error,
            )),
        }
    }

    /// Deletes everything in it. This can take some seconds.
    pub(crate) fn delete(self) -> Result<(), Error> {
        remove_all(&self.dir).map_err(|error| {
            Error::failed(format!("could not delete {}", self.dir.display()), error)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use nook_test_support::{TempHome, TestRepo};

    use super::*;

    struct Fixture {
        home: TempHome,
        repo: TestRepo,
    }

    impl Fixture {
        /// A repository that ignores `out/` and `cache/`, with a file in each.
        fn new() -> Self {
            let home = TempHome::new();
            let repo = TestRepo::init(home.path().join("repo"));
            repo.write(".gitignore", "out/\ncache/\n");
            repo.write("src/code", "x\n");
            repo.commit("initial commit");
            repo.write("out/deep/file", "x");
            repo.write("sub/cache/file", "x");
            Self { home, repo }
        }

        fn path(&self, path: &str) -> PathBuf {
            self.repo.path().join(path)
        }

        fn find(&self, dir: &str) -> Option<Output<'_>> {
            Output::find(self.repo.path(), Path::new(dir), &[]).unwrap()
        }

        fn trash(&self) -> Trash {
            Trash::new(self.home.path()).unwrap()
        }
    }

    #[test]
    fn output_that_git_ignores_goes_and_nothing_else() {
        let fixture = Fixture::new();
        fixture.repo.write("src/new", "x");
        let mut trash = fixture.trash();
        for dir in ["out", "./sub/cache"] {
            assert!(fixture.find(dir).unwrap().move_to(&mut trash).unwrap());
        }
        assert!(!fixture.path("out").exists());
        assert!(!fixture.path("sub/cache").exists());
        assert!(fixture.path("sub").exists());
        assert!(fixture.path("src/new").exists());

        let dir = trash.dir.clone();
        assert!(dir.exists());
        trash.delete().unwrap();
        assert!(!dir.exists());
        assert!(fixture.find("out").is_none(), "it is gone");
    }

    #[test]
    fn a_directory_that_ignores_itself_counts_as_ignored() {
        let fixture = Fixture::new();
        fixture.repo.write(".venv/.gitignore", "*\n");
        fixture.repo.write(".venv/lib", "x");
        assert!(fixture.find(".venv").is_some());
    }

    #[test]
    fn what_git_tracks_or_does_not_ignore_stays() {
        let fixture = Fixture::new();
        assert!(fixture.find("src").is_none(), "tracked");
        assert!(fixture.find("SRC").is_none(), "tracked in another case");
        fixture.repo.write("dist/new", "x");
        assert!(fixture.find("dist").is_none(), "not ignored");
        fixture.repo.git(&["add", "--force", "out/deep/file"]);
        assert!(fixture.find("out").is_none(), "ignored and tracked");
        fixture.repo.write("file", "x");
        assert!(fixture.find("file").is_none(), "no directory");
    }

    #[test]
    fn another_repository_and_what_is_in_it_stays() {
        let fixture = Fixture::new();
        fixture.repo.write("sub/cache/own/.git/HEAD", "x");
        fixture.repo.write("sub/cache/own/build/file", "x");
        assert!(fixture.find("sub/cache/own").is_none());
        assert!(fixture.find("sub/cache/own/build").is_none());
        assert!(fixture.find("sub/cache/own/.git").is_none());
    }

    #[test]
    fn what_nook_put_there_stays() {
        let fixture = Fixture::new();
        let find = |kept: &str| {
            Output::find(fixture.repo.path(), Path::new("./out"), &[kept.into()]).unwrap()
        };
        assert!(find("out/deep/file").is_none());
        assert!(find("out").is_none());
        assert!(find("output").is_some());
    }

    #[test]
    fn a_link_is_not_followed_out_of_the_worktree() {
        let fixture = Fixture::new();
        let mine = fixture.home.path().join("mine");
        fs::create_dir_all(mine.join("cache")).unwrap();
        fs::write(mine.join("cache/file"), "x").unwrap();
        fs::remove_dir_all(fixture.path("out")).unwrap();
        symlink(&mine, fixture.path("out")).unwrap();
        assert!(fixture.find("out").is_none());
        assert!(fixture.find("out/cache").is_none());

        // The agent puts the link there after Nook has looked.
        let found = fixture.find("sub/cache").unwrap();
        fs::rename(fixture.path("sub"), fixture.path("moved")).unwrap();
        symlink(&mine, fixture.path("sub")).unwrap();
        let mut trash = fixture.trash();
        found.move_to(&mut trash).unwrap();
        trash.delete().unwrap();

        assert!(mine.join("cache/file").exists());
    }

    #[test]
    fn what_became_tracked_after_nook_has_looked_goes_back() {
        let fixture = Fixture::new();
        let found = fixture.find("out").unwrap();
        fixture.repo.git(&["add", "--force", "out/deep/file"]);
        let mut trash = fixture.trash();

        assert!(!found.move_to(&mut trash).unwrap());
        trash.delete().unwrap();

        assert!(fixture.path("out/deep/file").exists());
    }

    #[test]
    fn what_an_earlier_removal_left_is_deleted_by_the_next_one() {
        let fixture = Fixture::new();
        let mut trash = fixture.trash();
        fixture.find("out").unwrap().move_to(&mut trash).unwrap();
        let moved = trash.dir.join("0/deep/file");
        assert!(moved.exists());
        // As if Nook was killed before it deleted that.
        drop(trash);

        let trash = fixture.trash();

        assert!(!moved.exists());
        trash.delete().unwrap();
    }
}
