//! Taking build output out of the worktree of a task that is over, before the worktree goes.
//!
//! The agent, a process that it left, and the user can change the worktree at any time. So a
//! directory is looked up without following a link, is moved out by its handle, and goes back if
//! Git then sees any difference. Only what was moved out is deleted.

use std::ffi::OsString;
use std::io;
use std::ops::ControlFlow;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, Dir, Mode, open, openat, statat};
use rustix::io::Errno;

use super::measure::Pace;
use super::walk::{Seen, walk};
use crate::Error;
use crate::delete::NO_LINK;
use crate::git::STATUS;
use crate::prepared::normalized;
use crate::task_dir::trash::Trash;
use crate::task_git::TaskGit;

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

/// What became of [`Output`] that was to be moved out of the worktree.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Moved {
    /// It is in the [`Trash`], and nobody needs it.
    Out,
    /// Something in it is needed, so it is in the worktree again.
    Back,
    /// The same, but something else is in its place by now, so it has this name next to that.
    Beside(OsString),
    /// Something in it is or may be needed, but it could not get back into the worktree. It is
    /// `at` this place, where it stays.
    Kept { at: PathBuf, why: Errno },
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

    /// Moves the directory to `trash`. If Git sees a difference, something in it was not ignored or
    /// is tracked by now, and it goes back. So it does if somebody has made a repository in it
    /// since it was looked up. If git fails, nobody can tell, so it goes back too, and the error is
    /// returned next to what became of it.
    ///
    /// # Errors
    ///
    /// Fails if the directory cannot be moved. It is where it was then.
    pub(crate) fn move_to(self, trash: &mut Trash) -> Result<(Moved, Result<(), Error>), Error> {
        let Self {
            git,
            parent,
            name,
            status: before,
        } = self;
        let place = trash.take(&parent, &name).map_err(|error| {
            let what = format!("could not move {} out of the worktree", name.display());
            Error::failed(what, io::Error::from(error))
        })?;
        let after = status(git);
        let mut go_on = || ControlFlow::Continue(());
        if after.as_ref().is_ok_and(|after| *after == before)
            && { trash.open(&place) }
                .is_ok_and(|inside| !can_have_repository(&inside, Path::new(&name), &mut go_on))
            && trash.clear(&place).is_ok()
        {
            return Ok((Moved::Out, Ok(())));
        }
        let moved = match trash.give_back(&place, &parent, &name) {
            Ok(back) if back == name => Moved::Back,
            Ok(other) => Moved::Beside(other),
            Err(why) => Moved::Kept {
                at: trash.keep(&place),
                why,
            },
        };
        Ok((moved, after.map(drop)))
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

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::time::Duration;

    use nook_test_support::{TempHome, TestRepo};
    use rustix::fs::{mkdirat, unlinkat};

    use super::*;
    use crate::descent::tests::make_deep;
    use crate::git::{Git, Hooks};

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

        /// The directory for temporary files.
        fn tmp(&self) -> PathBuf {
            let tmp = self.home.path().join("tmp");
            fs::create_dir_all(&tmp).unwrap();
            tmp
        }

        fn trash(&self) -> Trash {
            Trash::new(&self.tmp()).unwrap()
        }

        /// Whether `dir` could be moved out.
        fn moves(&self, dir: &str, trash: &mut Trash) -> bool {
            moved(self.find(dir).unwrap(), trash) == Moved::Out
        }
    }

    /// Moves `output` to `trash` while Git works.
    fn moved(output: Output<'_>, trash: &mut Trash) -> Moved {
        let (moved, compared) = output.move_to(trash).unwrap();
        compared.unwrap();
        moved
    }

    /// Lets the next `git status` in `repo` run `script` as long as `out/` is not there, so after
    /// Nook has moved it out and before it knows whether that was right. The repository has the
    /// file `file`, with `x` and a newline.
    pub(crate) fn once_out_is_gone(repo: &Path, file: &str, script: &str) {
        let program = format!("test -d out || {{ {script}; }}; cat");
        let git = |args: &[&str]| {
            let git = Git::new(Hooks::Off, None, repo);
            git.args(args).text().unwrap()
        };
        git(&["config", "filter.meanwhile.clean", &program]);
        let attributes = git(&["rev-parse", "--git-path", "info/attributes"]);
        let attributes = repo.join(attributes.trim());
        fs::create_dir_all(attributes.parent().unwrap()).unwrap();
        fs::write(attributes, format!("{file} filter=meanwhile\n")).unwrap();
        // It has the same size, so Git has to read it each time.
        fs::write(repo.join(file), "y\n").unwrap();
    }

    /// What [`once_out_is_gone`] runs so that Git sees a difference and `out/` cannot get back.
    pub(crate) const IN_THE_WAY: &str = "mkdir -p out/new out.nook-kept; echo > out.nook-kept/new";

    /// Lets that `git status` fail after it has run `script`.
    pub(crate) fn git_fails_once_out_is_gone(repo: &Path, file: &str, script: &str) {
        once_out_is_gone(repo, file, &format!("{script}; exit 1"));
        let git = Git::new(Hooks::Off, None, repo);
        let require = ["config", "filter.meanwhile.required", "true"];
        git.args(require).text().unwrap();
    }

    #[test]
    fn output_that_git_ignores_goes_and_nothing_else() {
        let fixture = Fixture::new();
        fixture.repo.write("src/new", "x");
        let mut trash = fixture.trash();
        for dir in ["out", "./sub/cache"] {
            assert!(fixture.moves(dir, &mut trash));
        }
        assert!(!fixture.path("out").exists());
        assert!(!fixture.path("sub/cache").exists());
        assert!(fixture.path("sub").exists());
        assert!(fixture.path("src/new").exists());

        assert!(Trash::is_left(&fixture.tmp()));
        trash.delete().unwrap();
        assert!(!Trash::is_left(&fixture.tmp()));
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
        assert!(fixture.moves("out", &mut trash));
        trash.delete().unwrap();

        assert!(!fixture.path("out").exists());
        assert!(!Trash::is_left(&fixture.tmp()));
    }

    #[test]
    fn a_repository_that_is_made_after_nook_has_looked_goes_back() {
        let fixture = Fixture::new();
        let found = fixture.find("out").unwrap();
        fixture.repo.write("out/deep/tool/.git/HEAD", "x");
        let mut trash = fixture.trash();

        assert_eq!(moved(found, &mut trash), Moved::Back);
        trash.delete().unwrap();

        assert!(fixture.path("out/deep/tool/.git/HEAD").exists());
        assert!(fixture.path("out/deep/file").exists());
    }

    #[test]
    fn output_goes_back_next_to_a_new_one() {
        let fixture = Fixture::new();
        let meanwhile = "mkdir -p out/new; echo > not-ignored";
        once_out_is_gone(fixture.repo.path(), "src/code", meanwhile);
        let mut trash = fixture.trash();

        let moved = moved(fixture.find("out").unwrap(), &mut trash);

        assert_eq!(moved, Moved::Beside("out.nook-kept".into()));
        assert!(fixture.path("out/new").exists());
        assert!(fixture.path("out.nook-kept/deep/file").exists());
        trash.delete().unwrap();
    }

    #[test]
    fn output_goes_back_if_git_fails_and_the_error_comes_with_its_place() {
        for (meanwhile, expected, now) in [
            ("true", Moved::Back, "out/deep/file"),
            (
                "mkdir -p out/new",
                Moved::Beside("out.nook-kept".into()),
                "out.nook-kept/deep/file",
            ),
        ] {
            let fixture = Fixture::new();
            git_fails_once_out_is_gone(fixture.repo.path(), "src/code", meanwhile);
            let mut trash = fixture.trash();

            let output = fixture.find("out").unwrap();
            let (moved, compared) = output.move_to(&mut trash).unwrap();

            assert_eq!(moved, expected);
            compared.unwrap_err();
            assert!(fixture.path(now).exists());
            trash.delete().unwrap();
        }
    }

    /// Git sees a difference, so nobody can say that it is not needed, although it has no
    /// repository.
    #[test]
    fn output_that_cannot_get_back_stays_and_nook_says_where() {
        let fixture = Fixture::new();
        once_out_is_gone(fixture.repo.path(), "src/code", IN_THE_WAY);
        let mut trash = fixture.trash();

        let moved = moved(fixture.find("out").unwrap(), &mut trash);

        let Moved::Kept { at, .. } = &moved else {
            panic!("{moved:?}");
        };
        assert_eq!(*at, fixture.home.path().join("tmp.kept/1"));
        trash.delete().unwrap();
        fs::remove_dir_all(fixture.tmp()).unwrap();
        assert!(at.join("deep/file").exists());
        assert!(!fixture.path("out/deep").exists());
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

    #[test]
    fn read_only_output_goes_too() {
        let fixture = Fixture::new();
        for dir in ["out/deep", "out"] {
            let read_only = fs::Permissions::from_mode(0o500);
            fs::set_permissions(fixture.path(dir), read_only).unwrap();
        }
        let mut trash = fixture.trash();
        assert!(fixture.moves("out", &mut trash));
        assert!(!fixture.path("out").exists());

        trash.delete().unwrap();
        assert!(!Trash::is_left(&fixture.tmp()));
    }

    /// The first removal does not hold the lock any more while it deletes.
    #[test]
    fn a_removal_that_still_deletes_leaves_what_the_next_one_moved_out() {
        let fixture = Fixture::new();
        let mut first = fixture.trash();
        assert!(fixture.moves("out", &mut first));
        let mut second = fixture.trash();
        assert!(fixture.moves("sub/cache", &mut second));

        first.delete().unwrap();

        assert!(Trash::is_left(&fixture.tmp()));
        second.delete().unwrap();
        assert!(!Trash::is_left(&fixture.tmp()));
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
        moved(found, &mut trash);
        trash.delete().unwrap();

        assert!(mine.join("cache/file").exists());
    }

    #[test]
    fn what_became_tracked_after_nook_has_looked_goes_back() {
        let fixture = Fixture::new();
        let found = fixture.find("out").unwrap();
        fixture.repo.git(&["add", "--force", "out/deep/file"]);
        let mut trash = fixture.trash();

        assert_eq!(moved(found, &mut trash), Moved::Back);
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
        assert!(fixture.moves("out", &mut trash));

        assert!(!ran.exists());
        fixture.repo.git(&["status"]);
        assert!(ran.exists(), "git alone runs it");
    }

    #[test]
    fn what_an_earlier_removal_left_is_deleted_by_the_next_one() {
        let fixture = Fixture::new();
        let mut trash = fixture.trash();
        assert!(fixture.moves("out", &mut trash));
        // As if Nook was killed before it deleted that.
        drop(trash);
        assert!(Trash::is_left(&fixture.tmp()));

        fixture.trash().delete().unwrap();

        assert!(!Trash::is_left(&fixture.tmp()));
        let kept = fixture.home.path().join("tmp.kept");
        assert!(!kept.exists(), "nobody needs it");
    }
}
