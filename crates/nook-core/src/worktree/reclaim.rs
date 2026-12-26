//! Taking build output out of the worktree of a task that is over, before the worktree goes.
//!
//! The agent, a process that it left, and the user can change the worktree at any time. So a
//! directory is looked up without following a link, is moved out by its handle, and goes back if
//! Git then sees any difference. Only what was moved out is deleted.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::ops::ControlFlow;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fs::{AtFlags, Dir, Mode, open, openat, renameat, statat};
use rustix::io::Errno;

use super::measure::Pace;
use super::walk::{Seen, walk};
use crate::Error;
use crate::delete::{NO_LINK, make_writable, remove_all};
use crate::git::STATUS;
use crate::prepared::normalized;
use crate::task_git::TaskGit;

/// How the name of each [`Trash`] begins.
const TRASH: &str = ".nook-reclaimed";

/// A directory with nothing but output that Git ignores.
#[derive(Debug)]
pub(crate) struct Output<'a> {
    git: &'a TaskGit,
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
    /// Looks up `dir` in the worktree of `git`. Returns `None` if there is no such directory or if it has
    /// to stay: it is or is in a link, it has a file that Git tracks or does not ignore, it is
    /// of another repository or has one anywhere below it, or it has to do with one of the paths
    /// `kept`, which Nook put there and which nothing makes again.
    ///
    /// # Errors
    ///
    /// Fails if the worktree cannot be read or git fails.
    pub(crate) fn find(
        git: &'a TaskGit,
        dir: &Path,
        kept: &[PathBuf],
    ) -> Result<Option<Self>, Error> {
        let Some((parent, name, inside)) = ignored(git, dir, kept)? else {
            return Ok(None);
        };
        let status = status(git)?;
        // Last, because it takes the longest, and somebody could make one meanwhile.
        if can_have_repository(&inside, dir, &mut || ControlFlow::Continue(())) {
            return Ok(None);
        }
        Ok(Some(Self {
            git,
            parent,
            name,
            status,
        }))
    }

    /// Moves the directory to `trash`. Returns whether it is there. If Git sees a difference,
    /// something in it was not ignored or is tracked by now, and it goes back. So it does if
    /// somebody has made a repository in it since it was looked up.
    ///
    /// # Errors
    ///
    /// Fails if the directory cannot be moved, or if git fails. It is in the worktree then, or still
    /// in `trash` if it could not go back, which must not be deleted without another search.
    pub(crate) fn move_to(self, trash: &mut Trash) -> Result<bool, Error> {
        let Self {
            git,
            parent,
            name,
            status: before,
        } = self;
        let failed = |error: Errno| {
            let what = format!("could not move {} out of the worktree", name.display());
            Error::failed(what, io::Error::from(error))
        };
        let moved = trash.moved.to_string();
        let out = || renameat(&parent, &name, &trash.handle, &moved);
        // A read-only directory cannot get into another one.
        out()
            .or_else(|_| make_writable(&parent, &name).and_then(|()| out()))
            .map_err(failed)?;
        trash.moved += 1;
        let after = status(git);
        let mut go_on = || ControlFlow::Continue(());
        if after.as_ref().is_ok_and(|after| *after == before)
            && openat(&trash.handle, &moved, NO_LINK, Mode::empty())
                .is_ok_and(|inside| !can_have_repository(&inside, Path::new(&name), &mut go_on))
        {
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

/// Whether [`Output::find`] would find `dir` now, for somebody who only wants to know. If `pace`
/// ends it, this says no.
///
/// # Errors
///
/// Fails as [`Output::find`] does, and also if `dir` cannot be searched: that can be over soon.
pub(crate) fn can_go(
    git: &TaskGit,
    dir: &Path,
    kept: &[PathBuf],
    pace: &mut Pace<'_>,
) -> Result<bool, Error> {
    let Some((_, _, inside)) = ignored(git, dir, kept)? else {
        return Ok(false);
    };
    match has_repository(&inside, &mut || pace.step()) {
        Ok(has) => Ok(!has),
        Err(Errno::CANCELED) => Ok(false),
        Err(error) => Err(Error::failed(
            format!("could not search {} for a repository", dir.display()),
            io::Error::from(error),
        )),
    }
}

/// Looks up `dir`, which has to be a directory that Git ignores with everything in it and that has
/// nothing to do with one of the paths `kept`.
fn ignored(git: &TaskGit, dir: &Path, kept: &[PathBuf]) -> Result<Option<LookedUp>, Error> {
    let dir = &*normalized(dir);
    let is_kept = |path: &PathBuf| path.starts_with(dir) || dir.starts_with(path);
    if kept.iter().any(is_kept) {
        return Ok(None);
    }
    let failed = |error: Errno| {
        let what = format!("could not look up {} in the worktree", dir.display());
        Error::failed(what, io::Error::from(error))
    };
    let Some(found) = look_up(git.worktree(), dir).map_err(failed)? else {
        return Ok(None);
    };
    // The entries of `nook.toml` are paths and no patterns.
    let list = ["--literal-pathspecs", "ls-files", "-z", "--cached"];
    let list = git.git_with_its_index(&list);
    let list = list.args(["--others", "--exclude-standard", "--"]);
    Ok(list.args([dir]).entries()?.is_empty().then_some(found))
}

/// Whether `inside`, which is `dir`, can have a repository. What cannot be searched can have one.
fn can_have_repository(
    inside: &OwnedFd,
    dir: &Path,
    step: &mut dyn FnMut() -> ControlFlow<()>,
) -> bool {
    let can_have = has_repository(inside, step).unwrap_or(true);
    if can_have {
        tracing::debug!("kept {}, which can have a repository", dir.display());
    }
    can_have
}

/// What Git says about the worktree of `git`, without what differs inside a submodule. Git would
/// run in there with its settings, which an agent can write, and which can name programs. No
/// output is taken out of a submodule, so nothing in there is at stake.
fn status(git: &TaskGit) -> Result<Vec<String>, Error> {
    let status = git.git_with_its_index(&STATUS);
    status.args(["--ignore-submodules=dirty"]).entries()
}

/// The directory that has another one, the name of that one in it, and that one, both opened.
type LookedUp = (OwnedFd, OsString, OwnedFd);

/// Looks up `dir`. Returns `None` if a part of the path is missing, is no directory but for example
/// a link, or is a repository of its own.
fn look_up(worktree: &Path, dir: &Path) -> Result<Option<LookedUp>, Errno> {
    let mut found = None;
    let mut parent = open(worktree, NO_LINK, Mode::empty())?;
    for name in dir {
        if let Some((_, inside)) = found.take() {
            parent = inside;
        }
        // Where the case of a name does not matter, Git would not find the files of `SRC`.
        let mut entries = Dir::read_from(&parent)?.filter_map(Result::ok);
        let entry = entries.find(|entry| entry.file_name().to_bytes() == name.as_bytes());
        let Some(entry) = entry else {
            return Ok(None);
        };
        let inside = match openat(&parent, entry.file_name(), NO_LINK, Mode::empty()) {
            Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(None),
            opened => opened?,
        };
        if statat(&inside, ".git", AtFlags::SYMLINK_NOFOLLOW).is_ok() {
            return Ok(None);
        }
        found = Some((name.to_owned(), inside));
    }
    Ok(found.map(|(name, inside)| (parent, name, inside)))
}

/// Whether a `.git` is anywhere below `dir`: the directory of a repository, or the file of a
/// worktree or a submodule. Git says nothing about a repository in a directory that it ignores,
/// and its commits may be nowhere else. No link is followed. It fails if `step`, which is asked
/// before each entry, ends it.
fn has_repository(dir: &OwnedFd, step: &mut dyn FnMut() -> ControlFlow<()>) -> Result<bool, Errno> {
    let mut found = Ok(false);
    let _ = walk(dir, (), &mut |(), seen| {
        if step().is_break() {
            found = Err(Errno::CANCELED);
            return ControlFlow::Break(());
        }
        found = match seen {
            Seen::Entry { name, .. } if name == c".git" => Ok(true),
            Seen::Entry { .. } => return ControlFlow::Continue(Some(())),
            Seen::Failed(error) => Err(error),
        };
        ControlFlow::Break(())
    });
    found
}

impl Trash {
    /// Makes an empty one in `parent`, the directory for the temporary files of the task, so
    /// that it goes with the task if Nook is killed. What is there from an earlier one is
    /// deleted, unless it can have a repository. That one may still be deleting it, so each has a
    /// name of its own.
    ///
    /// The caller holds the [`ProjectLock`](crate::lock::ProjectLock) from here until the last
    /// [`Output::move_to`], so nothing is still on its way to or from an earlier one.
    pub(crate) fn new(parent: &Path) -> Result<Self, Error> {
        static MADE: AtomicU64 = AtomicU64::new(0);

        let number = MADE.fetch_add(1, Ordering::Relaxed);
        let dir = parent.join(format!("{TRASH}-{number}"));
        let made = left_in(parent)
            .and_then(|left| left.iter().try_for_each(|left| delete_left(left)))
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

    /// Whether `parent` has something from an earlier one, because Nook was killed or could not
    /// delete it.
    pub(crate) fn is_left(parent: &Path) -> bool {
        left_in(parent).is_ok_and(|left| !left.is_empty())
    }

    /// Deletes everything in it. This can take some seconds.
    pub(crate) fn delete(self) -> Result<(), Error> {
        remove_all(&self.dir).map_err(|error| {
            Error::failed(format!("could not delete {}", self.dir.display()), error)
        })
    }
}

/// Deletes the earlier [`Trash`] at the path `left`. Nook can have been killed after it had moved
/// something there and before it had searched that again, so what can have a repository stays.
fn delete_left(left: &Path) -> io::Result<()> {
    let mut go_on = || ControlFlow::Continue(());
    let can_go = open(left, NO_LINK, Mode::empty())
        .is_ok_and(|inside| !can_have_repository(&inside, left, &mut go_on));
    if can_go {
        return remove_all(left);
    }
    tracing::warn!(
        "Nook does not delete {}, which it has moved out of a worktree, because a Git repository \
         can be in it; move what you need to another place, and delete the rest",
        left.display()
    );
    Ok(())
}

/// The path of every [`Trash`] in `parent`.
fn left_in(parent: &Path) -> io::Result<Vec<PathBuf>> {
    let mut left = Vec::new();
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if entry.file_name().as_bytes().starts_with(TRASH.as_bytes()) {
            left.push(entry.path());
        }
    }
    Ok(left)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::time::Duration;

    use nook_test_support::{TempHome, TestRepo};
    use rustix::fs::{mkdirat, unlinkat};

    use super::*;
    use crate::descent::tests::make_deep;

    struct Fixture {
        git: TaskGit,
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
            let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
            Self { git, home, repo }
        }

        fn path(&self, path: &str) -> PathBuf {
            self.repo.path().join(path)
        }

        fn find(&self, dir: &str) -> Option<Output<'_>> {
            Output::find(&self.git, Path::new(dir), &[]).unwrap()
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
    fn output_with_a_repository_anywhere_below_stays() {
        let fixture = Fixture::new();
        fixture.repo.write("out/deep/.github/file", "x");
        fixture.repo.write("out/deep/x.git/file", "x");
        assert!(fixture.find("out").is_some(), "it has no repository");
        // The second one is the file that a worktree or a submodule has.
        for repository in ["out/deep/tool/.git/HEAD", "sub/cache/tool/.git"] {
            fixture.repo.write(repository, "x");
        }
        assert!(fixture.find("out").is_none(), "a directory");
        assert!(fixture.find("sub/cache").is_none(), "a file");
    }

    /// More levels than the daemon can have files open, and than a path of the system can have.
    #[test]
    fn output_goes_however_deep_it_is_and_a_repository_there_is_seen() {
        let fixture = Fixture::new();
        let deepest = make_deep(&fixture.path("out"));
        assert!(fixture.find("out").is_some());
        mkdirat(&deepest, ".git", Mode::RWXU).unwrap();
        assert!(fixture.find("out").is_none());
        unlinkat(&deepest, ".git", AtFlags::REMOVEDIR).unwrap();

        let mut trash = fixture.trash();
        assert!(fixture.find("out").unwrap().move_to(&mut trash).unwrap());
        trash.delete().unwrap();

        assert!(!fixture.path("out").exists());
        assert!(!Trash::is_left(fixture.home.path()));
    }

    #[test]
    fn a_repository_that_is_made_after_nook_has_looked_goes_back() {
        let fixture = Fixture::new();
        let found = fixture.find("out").unwrap();
        fixture.repo.write("out/deep/tool/.git/HEAD", "x");
        let mut trash = fixture.trash();

        assert!(!found.move_to(&mut trash).unwrap());
        trash.delete().unwrap();

        assert!(fixture.path("out/deep/tool/.git/HEAD").exists());
        assert!(fixture.path("out/deep/file").exists());
    }

    #[test]
    fn who_only_wants_to_know_can_end_the_search() {
        let fixture = Fixture::new();
        let mut asked = 0;
        for may_ask in 0..=2 {
            asked = 0;
            let mut go_on = || {
                asked += 1;
                asked <= may_ask
            };
            let mut pace = Pace::new(Duration::ZERO, &mut go_on);
            let found = can_go(&fixture.git, Path::new("out"), &[], &mut pace).unwrap();
            // There are a directory and a file in it.
            assert_eq!(found, may_ask == 2);
            assert_eq!(pace.step().is_break(), may_ask < 2 || asked > 2);
        }
        assert_eq!(asked, 3);
    }

    #[test]
    fn output_that_cannot_be_searched_stays() {
        let fixture = Fixture::new();
        let deep = fixture.path("out/deep");
        let set = |mode| fs::set_permissions(&deep, fs::Permissions::from_mode(mode)).unwrap();
        set(0o000);
        if fs::read_dir(&deep).is_ok() {
            // Root can read everything.
            return;
        }
        let found = fixture.find("out").is_some();
        let mut go_on = || true;
        let mut pace = Pace::new(Duration::MAX, &mut go_on);
        let mut can_go = || can_go(&fixture.git, Path::new("out"), &[], &mut pace);
        let asked = can_go();
        set(0o700);
        assert!(!found);
        let says = asked.unwrap_err().to_string();
        assert_eq!(says, "could not search out for a repository");
        assert!(can_go().unwrap());
        assert!(fixture.find("out").is_some());
    }

    /// Nook was killed after it had moved the output and before it looked at it again.
    #[test]
    fn a_repository_that_an_earlier_nook_has_moved_out_stays() {
        let fixture = Fixture::new();
        let left = |name: &str| fixture.home.path().join(format!("{TRASH}-{name}"));
        fs::create_dir_all(left("a/0/tool/.git")).unwrap();
        fs::create_dir_all(left("b/0/deep")).unwrap();

        let trash = fixture.trash();

        assert!(left("a/0/tool/.git").exists());
        assert!(!left("b").exists());
        trash.delete().unwrap();
    }

    #[test]
    fn read_only_output_goes_too() {
        let fixture = Fixture::new();
        for dir in ["out/deep", "out"] {
            let read_only = fs::Permissions::from_mode(0o500);
            fs::set_permissions(fixture.path(dir), read_only).unwrap();
        }
        let mut trash = fixture.trash();
        assert!(fixture.find("out").unwrap().move_to(&mut trash).unwrap());
        assert!(!fixture.path("out").exists());

        let dir = trash.dir.clone();
        trash.delete().unwrap();
        assert!(!dir.exists());
    }

    /// The first removal does not hold the lock any more while it deletes.
    #[test]
    fn a_removal_that_still_deletes_leaves_what_the_next_one_moved_out() {
        let fixture = Fixture::new();
        let mut first = fixture.trash();
        fixture.find("out").unwrap().move_to(&mut first).unwrap();
        let mut second = fixture.trash();
        { fixture.find("sub/cache").unwrap().move_to(&mut second) }.unwrap();

        first.delete().unwrap();

        assert!(second.dir.join("0/file").exists());
        second.delete().unwrap();
        assert!(!Trash::is_left(fixture.home.path()));
    }

    #[test]
    fn what_nook_put_there_stays() {
        let fixture = Fixture::new();
        let find =
            |kept: &str| Output::find(&fixture.git, Path::new("./out"), &[kept.into()]).unwrap();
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

    /// The agent can write the settings of a submodule.
    #[test]
    fn output_goes_without_running_a_program_that_a_submodule_names() {
        let fixture = Fixture::new();
        let library = TestRepo::init(fixture.home.path().join("library"));
        library.write("file", "x\n");
        library.commit("a library");
        let library = library.path().to_str().unwrap();
        let allow = ["-c", "protocol.file.allow=always"];
        let add = ["submodule", "--quiet", "add", library, "library"];
        fixture.repo.git(&[&allow[..], &add].concat());
        fixture.repo.commit("add a library");
        let ran = fixture.home.path().join("ran");
        let program = format!("touch '{}'; cat", ran.display());
        let set = ["-C", "library", "config", "filter.agent.clean", &program];
        fixture.repo.git(&set);
        let info = fixture.path(".git/modules/library/info");
        fs::create_dir_all(&info).unwrap();
        fs::write(info.join("attributes"), "* filter=agent\n").unwrap();
        fixture.repo.write("library/file", "y\n");

        let mut trash = fixture.trash();
        assert!(fixture.find("out").unwrap().move_to(&mut trash).unwrap());

        assert!(!ran.exists());
        fixture.repo.git(&["status"]);
        assert!(ran.exists(), "git alone runs it");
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
