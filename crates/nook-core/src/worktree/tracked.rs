//! Finding out whether tracked files changed while a setup ran again.
//!
//! A setup that runs again works in a worktree with a commit to check. What it changed there and
//! did not finish would be taken for a change of the task: a recheck would refuse the worktree,
//! and a retry would commit it as the work of the agent. Nook changes nothing itself, because it
//! cannot know whether the setup or a person made a change.
//!
//! An agent has worked in the worktree, so Git must not run there with settings that the agent
//! can write unnoticed: they can name programs. [`TaskGit`] knows the repository of the worktree
//! from before the setup, and uses only the objects of a submodule.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::task::spawn_blocking;

use crate::Error;
use crate::error::describe;
use crate::git::listed;
use crate::prepared::file_hash;
use crate::task_git::{TaskGit, gitlinks};

/// How many files an error names.
const MAX_NAMED: usize = 10;

/// What stands for the commit that is checked out among the paths. A person can read it, and no
/// file is likely to have this name.
const HEAD: &str = "HEAD (the commit that is checked out)";

/// The commit of a worktree, and the tracked files that differ from it, also those in its
/// submodules.
#[derive(Debug, Default)]
pub(super) struct Tracked {
    files: BTreeMap<PathBuf, State>,
    /// The submodules whose files could not be compared.
    unknown: BTreeSet<PathBuf>,
}

/// How a file differs from the commit.
#[derive(Debug, PartialEq, Eq)]
struct State {
    /// What Git says about it: its modes, and its content in the commit and in the index. Empty
    /// for a file in a submodule.
    record: Vec<u8>,
    /// What is on the disk, of which Git says only that it differs. For a submodule, the commit
    /// that is checked out in there.
    content: Option<String>,
    link: Option<PathBuf>,
    /// The permission of its owner to run it, the only one that Git knows.
    executable: Option<u32>,
}

impl State {
    fn of(path: &Path, record: &[u8]) -> Self {
        let mode = fs::symlink_metadata(path).map(|found| found.permissions().mode());
        Self {
            record: record.to_vec(),
            content: file_hash(path),
            link: fs::read_link(path).ok(),
            executable: mode.ok().map(|mode| mode & 0o100),
        }
    }
}

impl Tracked {
    pub(super) async fn look(git: &Arc<TaskGit>) -> Result<Self, Error> {
        let git = Arc::clone(git);
        spawn_blocking(move || Self::read(&git))
            .await
            .expect("comparing the tracked files does not panic")
    }

    fn read(git: &TaskGit) -> Result<Self, Error> {
        let args = [
            "status",
            "--porcelain=v2",
            "--branch",
            "--no-ahead-behind",
            "-z",
            "--untracked-files=no",
            // Compared below. Git would run in them with their settings.
            "--ignore-submodules=dirty",
            "--no-renames",
        ];
        let mut tracked = Self::default();
        let status = git.git_with_its_index(&args).attributes_from("HEAD");
        for record in status.bytes()?.split(|&byte| byte == 0) {
            if let Some(path) = path_in(record) {
                let state = State::of(&git.worktree().join(path), record);
                tracked.files.insert(path.to_path_buf(), state);
            }
        }
        let entries = ["ls-files", "--stage", "-z"];
        let entries = git.git_with_its_index(&entries).text()?;
        for (path, commit) in gitlinks(&entries) {
            tracked.add_submodule(git, Path::new(path), commit)?;
        }
        Ok(tracked)
    }

    /// Adds the submodule at `path` if another commit than `commit` is checked out in there, and
    /// its files that differ from `commit`, also those in its own submodules. One that cannot
    /// be compared is no error, because the setup has to run all the same.
    fn add_submodule(&mut self, git: &TaskGit, path: &Path, commit: &str) -> Result<(), Error> {
        let dir = git.worktree().join(path);
        // It is not filled in, and Git would look at the repository around it.
        if fs::symlink_metadata(dir.join(".git")).is_err() {
            if fs::read_dir(&dir).is_ok_and(|mut entries| entries.next().is_some()) {
                self.unknown.insert(path.to_path_buf());
            }
            return Ok(());
        }
        let found = git.checked_out_in(path).and_then(|head| {
            if let Some(head) = head.filter(|head| head != commit) {
                let state = self.files.entry(path.to_path_buf());
                state.or_insert_with(|| State::of(&dir, b"")).content = Some(head);
            }
            git.look_into_submodule(path, commit)
        });
        let found = match found {
            Ok(found) => found,
            Err(error) => {
                let error = describe(&error);
                tracing::warn!(submodule = %dir.display(), error, "could not compare it");
                self.unknown.insert(path.to_path_buf());
                return Ok(());
            }
        };
        for file in found.modified {
            let state = State::of(&dir.join(&file), b"");
            self.files.insert(path.join(&file), state);
        }
        for (nested, commit) in gitlinks(&found.entries) {
            self.add_submodule(git, &path.join(nested), commit)?;
        }
        Ok(())
    }

    /// The paths of what is not the same in `later`, without the files of a submodule that could
    /// be compared only once: what differs there can be a change from before the setup.
    pub(super) fn changed_until(&self, later: &Self) -> Vec<PathBuf> {
        let paths: BTreeSet<&PathBuf> = self.files.keys().chain(later.files.keys()).collect();
        let is_known = |path: &Path| {
            let mut above = path.ancestors().skip(1);
            !above.any(|dir| self.unknown.contains(dir) || later.unknown.contains(dir))
        };
        let changed = paths.into_iter().filter(|path| is_known(path));
        let changed = changed.filter(|path| self.files.get(*path) != later.files.get(*path));
        changed.cloned().collect()
    }
}

/// The path in a `record` of `git status --porcelain=v2`. `None` for a line that is about no file
/// and no commit.
fn path_in(record: &[u8]) -> Option<&Path> {
    if record.starts_with(b"# branch.oid ") {
        return Some(Path::new(HEAD));
    }
    let count = match record.first()? {
        b'1' => 9,
        // It has a conflict.
        b'u' => 11,
        _ => return None,
    };
    let fields = record.splitn(count, |&byte| byte == b' ');
    fields.last().map(|path| Path::new(OsStr::from_bytes(path)))
}

/// The first of `paths`, for an error, and how many there are besides.
pub(super) fn named(paths: &[PathBuf]) -> String {
    let first = paths.iter().take(MAX_NAMED);
    let first: Vec<_> = first.map(|path| path.to_string_lossy()).collect();
    let mut named = listed(&first).replace('\n', ", ");
    if paths.len() > MAX_NAMED {
        let _ = write!(named, ", and {} more", paths.len() - MAX_NAMED);
    }
    named
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use nook_test_support::{TempHome, TestRepo, write_executable};

    use super::*;

    /// A repository with the submodule `sub`, which has the submodule `inner`. In each, the file
    /// `edited` differs from the commit already.
    fn repo(home: &TempHome) -> TestRepo {
        let add = |repo: &TestRepo, submodule: &TestRepo, name: &str| {
            let submodule = submodule.path().to_str().unwrap();
            let add = ["submodule", "--quiet", "add", submodule, name];
            repo.git(&[&["-c", "protocol.file.allow=always"][..], &add].concat());
        };
        let library = |name: &str| {
            let library = TestRepo::init(home.path().join(name));
            library.write("edited", "x\n").write("clean", "x\n");
            library
        };
        let (inner, outer) = (library("inner"), library("outer"));
        inner.commit("a library");
        add(&outer, &inner, "inner");
        outer.commit("a library with another one");
        let repo = TestRepo::init(home.path().join("repo"));
        for path in ["clean", "edited", "link", "src/file"] {
            repo.write(path, "x\n");
        }
        repo.write(".gitignore", "ignored\n");
        add(&repo, &outer, "sub");
        let allow = ["-c", "protocol.file.allow=always"];
        let fill_in = ["submodule", "--quiet", "update", "--init", "--recursive"];
        repo.git(&[&allow[..], &fill_in].concat());
        repo.commit("initial commit");
        for path in ["edited", "sub/edited", "sub/inner/edited"] {
            repo.write(path, "of the agent\n");
        }
        repo
    }

    fn open(repo: &TestRepo) -> TaskGit {
        TaskGit::open(repo.path(), repo.path().join("../index")).unwrap()
    }

    fn changed_by(change: impl FnOnce(&TestRepo)) -> Vec<String> {
        let home = TempHome::new();
        let repo = repo(&home);
        let git = open(&repo);
        let before = Tracked::read(&git).unwrap();
        change(&repo);
        let changed = before.changed_until(&Tracked::read(&git).unwrap());
        let changed = changed.iter().map(|path| path.to_str().unwrap().to_owned());
        changed.collect()
    }

    fn writes(path: &str, contents: &str) -> impl FnOnce(&TestRepo) {
        move |repo| {
            repo.write(path, contents);
        }
    }

    #[test]
    fn every_change_of_a_tracked_file_is_found() {
        assert_eq!(changed_by(writes("clean", "y\n")), ["clean"]);
        let deletes = |repo: &TestRepo| {
            repo.delete("clean");
        };
        assert_eq!(changed_by(deletes), ["clean"]);
        let executable = |repo: &TestRepo| {
            let mode = fs::Permissions::from_mode(0o755);
            fs::set_permissions(repo.path().join("clean"), mode).unwrap();
        };
        assert_eq!(changed_by(executable), ["clean"]);
        assert_eq!(changed_by(writes(".gitignore", "*\n")), [".gitignore"]);
        let to_link = |repo: &TestRepo| {
            repo.delete("link");
            symlink("clean", repo.path().join("link")).unwrap();
        };
        assert_eq!(changed_by(to_link), ["link"]);
        for option in ["--force", "--intent-to-add"] {
            let adds = |repo: &TestRepo| {
                repo.write("new", "y\n");
                repo.git(&["add", option, "new"]);
            };
            assert_eq!(changed_by(adds), ["new"], "{option}");
        }
    }

    /// Git says the same about such a file before and after it.
    #[test]
    fn another_change_of_a_file_that_differed_before_is_found() {
        let set_mode = |path: &'static str, mode| {
            move |repo: &TestRepo| {
                let mode = fs::Permissions::from_mode(mode);
                fs::set_permissions(repo.path().join(path), mode).unwrap();
            }
        };
        for path in ["edited", "sub/edited", "sub/inner/edited"] {
            assert_eq!(changed_by(writes(path, "of the setup\n")), [path]);
            assert_eq!(changed_by(set_mode(path, 0o744)), [path]);
            // Git does not know this permission.
            assert_eq!(changed_by(set_mode(path, 0o600)), Vec::<String>::new());
        }
        let adds = |repo: &TestRepo| {
            repo.git(&["add", "edited"]);
        };
        assert_eq!(changed_by(adds), ["edited"]);
        let home = TempHome::new();
        let repo = repo(&home);
        let git = open(&repo);
        let link_to = |target: &str| {
            fs::remove_file(repo.path().join("link")).unwrap();
            symlink(target, repo.path().join("link")).unwrap();
            Tracked::read(&git).unwrap()
        };
        let (before, later) = (link_to("clean"), link_to("edited"));
        assert_eq!(before.changed_until(&later), [PathBuf::from("link")]);
    }

    #[test]
    fn a_commit_is_found_also_one_in_a_submodule() {
        let commits = |repo: &TestRepo| drop(repo.commit("of the setup"));
        assert_eq!(changed_by(commits), [HEAD, "edited"]);
        let in_submodule = |repo: &TestRepo| {
            let sub = repo.path().join("sub");
            let sub = ["-C", sub.to_str().unwrap()];
            repo.git(&[&sub[..], &["commit", "-qam", "of the setup"]].concat());
        };
        assert_eq!(changed_by(in_submodule), ["sub"]);
    }

    /// Git says only that such a submodule differs, before and after it.
    #[test]
    fn another_commit_in_a_submodule_that_differed_before_is_found() {
        let home = TempHome::new();
        let repo = repo(&home);
        for path in ["sub/inner", "sub"] {
            let dir = repo.path().join(path);
            let commits = || {
                let commit = ["commit", "-q", "--allow-empty", "-m", "another one"];
                repo.git(&[&["-C", dir.to_str().unwrap()][..], &commit].concat());
                Tracked::read(&open(&repo)).unwrap()
            };
            let before = commits();
            assert_eq!(before.changed_until(&commits()), [PathBuf::from(path)]);
        }
    }

    /// Git fetches a commit that is missing in a repository that says so, with a program that
    /// its settings name.
    #[test]
    fn no_program_runs_if_the_commit_that_is_checked_out_in_a_submodule_is_missing() {
        let home = TempHome::new();
        let repo = repo(&home);
        let sub = repo.path().join("sub");
        let in_sub = |args: &[&str]| repo.git(&[&["-C", sub.to_str().unwrap()][..], args].concat());
        let ran = home.path().join("ran");
        let program = home.path().join("upload-pack");
        let script = format!("#!/bin/sh\ntouch '{}'\nexit 1\n", ran.display());
        write_executable(&program, &script);
        let git_dir = in_sub(&["rev-parse", "--absolute-git-dir"]);
        in_sub(&["config", "core.repositoryFormatVersion", "1"]);
        in_sub(&["config", "extensions.partialClone", "origin"]);
        let program = program.to_str().unwrap();
        in_sub(&["config", "remote.origin.uploadpack", program]);
        let before = Tracked::read(&open(&repo)).unwrap();
        let missing = "c0de".repeat(10);
        fs::write(Path::new(&git_dir).join("HEAD"), format!("{missing}\n")).unwrap();

        let later = Tracked::read(&open(&repo)).unwrap();

        assert_eq!(before.changed_until(&later), [PathBuf::from("sub")]);
        assert!(!ran.exists());
        let _ = crate::bases::has_commit(&sub, &missing);
        assert!(ran.exists(), "to look for the commit runs it");
    }

    /// The agent can write the settings of a submodule, and those of another repository that it
    /// puts in place of the one of the worktree.
    #[test]
    fn no_program_runs_that_the_settings_of_another_repository_name() {
        let home = TempHome::new();
        let repo = repo(&home);
        let ran = home.path().join("ran");
        let program = home.path().join("filter");
        write_executable(
            &program,
            &format!("#!/bin/sh\ntouch '{}'\ncat\n", ran.display()),
        );
        let has_run = || fs::remove_file(&ran).is_ok();
        let in_dir = |dir: &Path, args: &[&str]| {
            repo.git(&[&["-C", dir.to_str().unwrap()][..], args].concat())
        };
        let use_filter = |dir: &Path| {
            let filter = program.to_str().unwrap();
            in_dir(dir, &["config", "filter.agent.clean", filter]);
            let args = ["rev-parse", "--path-format=absolute", "--git-path", "info"];
            let info = PathBuf::from(in_dir(dir, &args));
            fs::create_dir_all(&info).unwrap();
            fs::write(info.join("attributes"), "* filter=agent\n").unwrap();
        };
        let worktree = home.path().join("worktree");
        let add = ["worktree", "add", "--quiet", "-b", "task"];
        repo.git(&[&add[..], &[worktree.to_str().unwrap()]].concat());
        let git_of_worktree = TaskGit::open(&worktree, home.path().join("index-2")).unwrap();

        for submodule in ["sub", "sub/inner"] {
            let submodule = repo.path().join(submodule);
            use_filter(&submodule);
            // Git needs the filter only for a file that still has its size.
            fs::write(submodule.join("clean"), "y\n").unwrap();
            Tracked::read(&open(&repo)).unwrap();
            assert!(!has_run(), "{}", submodule.display());
            in_dir(&submodule, &["status"]);
            assert!(has_run(), "git alone runs it");
        }

        let other = TestRepo::init(home.path().join("other"));
        for file in ["clean", "edited"] {
            other.write(file, "y\n");
        }
        other.commit("initial commit");
        use_filter(other.path());
        let pointer = format!("gitdir: {}\n", other.path().join(".git").display());
        fs::write(worktree.join(".git"), pointer).unwrap();
        Tracked::read(&git_of_worktree).unwrap();
        assert!(!has_run());
        in_dir(&worktree, &["status"]);
        assert!(has_run(), "git alone runs it");
    }

    /// The setup may be what fetches it.
    #[test]
    fn a_submodule_without_its_commit_is_left_out() {
        let home = TempHome::new();
        let repo = repo(&home);
        let missing = format!("160000,{},sub", "c0de".repeat(10));
        repo.git(&["update-index", "--cacheinfo", &missing]);
        let read = || Tracked::read(&open(&repo)).unwrap();
        let before = read();
        repo.write("sub/clean", "y\n").write("clean", "y\n");
        assert_eq!(before.changed_until(&read()), [PathBuf::from("clean")]);
    }

    /// Or else what the agent changed in there would count as a change of the setup.
    #[test]
    fn a_submodule_that_can_be_compared_only_once_is_left_out() {
        let home = TempHome::new();
        let repo = repo(&home);
        let read = || Tracked::read(&open(&repo)).unwrap();
        let known = read();
        let changed = |before: &Tracked, later: &Tracked| {
            let changed = before.changed_until(later).into_iter();
            let changed = changed.map(|path| path.to_str().unwrap().to_owned());
            changed.collect::<Vec<_>>()
        };

        // The commit of the submodule itself is still compared.
        let commit = repo.git(&["rev-parse", ":sub"]);
        let use_commit = |commit: &str| {
            let entry = format!("160000,{commit},sub");
            repo.git(&["update-index", "--cacheinfo", &entry]);
        };
        use_commit(&"c0de".repeat(10));
        let missing = read();
        assert_eq!(changed(&known, &missing), ["sub"]);
        assert_eq!(changed(&missing, &known), ["sub"]);
        use_commit(&commit);

        for submodule in ["sub/inner", "sub"] {
            let dir = repo.path().join(submodule);
            let (git, aside) = (dir.join(".git"), home.path().join("aside"));
            fs::rename(&git, &aside).unwrap();
            let without = read();
            assert_eq!(changed(&known, &without), Vec::<String>::new());
            assert_eq!(changed(&without, &known), Vec::<String>::new());
            fs::rename(&aside, &git).unwrap();
        }
    }

    /// Git calls such a file an error, and for such a directory it would take the repository
    /// around it.
    #[test]
    fn a_submodule_whose_git_is_no_repository_is_left_out_and_the_rest_is_compared() {
        let home = TempHome::new();
        let repo = repo(&home);
        let read = || Tracked::read(&open(&repo)).unwrap();
        for (submodule, still) in [("sub/inner", "sub/clean"), ("sub", "clean")] {
            let git = repo.path().join(submodule).join(".git");
            let aside = home.path().join("aside");
            let known = read();
            fs::rename(&git, &aside).unwrap();
            let none = Vec::<PathBuf>::new();

            fs::write(&git, "no repository\n").unwrap();
            let with_file = read();
            assert_eq!(known.changed_until(&with_file), none, "{submodule}");
            assert_eq!(with_file.changed_until(&known), none, "{submodule}");
            fs::remove_file(&git).unwrap();

            fs::create_dir(&git).unwrap();
            let with_dir = read();
            assert_eq!(known.changed_until(&with_dir), none, "{submodule}");
            assert_eq!(with_dir.changed_until(&known), none, "{submodule}");
            let error = open(&repo).checked_out_in(Path::new(submodule));
            assert!(error.is_err(), "{submodule}");

            repo.write(still, "y\n");
            assert_eq!(with_dir.changed_until(&read()), [PathBuf::from(still)]);
            repo.write(still, "x\n");
            fs::remove_dir(&git).unwrap();
            fs::rename(&aside, &git).unwrap();
        }
    }

    /// Nothing of the agent can be in an empty one.
    #[test]
    fn changes_in_a_submodule_that_the_setup_fills_in_or_empties_are_found() {
        let home = TempHome::new();
        let repo = repo(&home);
        let read = || Tracked::read(&open(&repo)).unwrap();
        let filled = read();
        let inner = repo.path().join("sub/inner");
        fs::remove_dir_all(&inner).unwrap();
        fs::create_dir(&inner).unwrap();
        let empty = read();
        let edited = [PathBuf::from("sub/inner/edited")];
        assert_eq!(empty.changed_until(&filled), edited);
        assert_eq!(filled.changed_until(&empty), edited);
    }

    #[test]
    fn untracked_files_are_no_change_also_in_a_submodule() {
        let builds = |repo: &TestRepo| {
            for path in ["new", "ignored", "src/new", "sub/new"] {
                repo.write(path, "y\n");
            }
            // The same content, written again.
            repo.write("clean", "x\n").write("edited", "of the agent\n");
        };
        assert_eq!(changed_by(builds), Vec::<String>::new());
    }

    #[test]
    fn a_path_is_read_with_all_its_bytes_also_with_a_conflict() {
        let path = Path::new(OsStr::from_bytes(b"a \xff b"));
        let changed = b"1 .M N... 100644 100644 100644 c0de c0de a \xff b";
        assert_eq!(path_in(changed), Some(path));
        let conflict = b"u UU N... 100644 100644 100644 100644 c0 c1 c2 a \xff b";
        assert_eq!(path_in(conflict), Some(path));
        for other in [&b""[..], b"# branch.head main", b"? new"] {
            assert_eq!(path_in(other), None);
        }
    }

    #[test]
    fn an_error_names_ten_files_at_most() {
        let paths: Vec<_> = (1..=12)
            .map(|number| PathBuf::from(number.to_string()))
            .collect();
        assert_eq!(named(&paths[..1]), "1");
        assert_eq!(named(&paths[..10]), "1, 2, 3, 4, 5, 6, 7, 8, 9, 10");
        let all = "1, 2, 3, 4, 5, 6, 7, 8, 9, 10, and 2 more";
        assert_eq!(named(&paths), all);
    }
}
