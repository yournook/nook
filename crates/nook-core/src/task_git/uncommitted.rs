//! What is not committed in the worktree of a task, before the worktree goes.
//!
//! `git status` would run in each submodule with the settings of that submodule, which an agent
//! can write, and which can name programs. So the submodules are compared here, with
//! [`compare_submodule`](TaskGit::compare_submodule), which uses only their objects.

use std::path::{Path, PathBuf};

use super::{Compared, TaskGit, gitlinks, known_path, paths};
use crate::Error;
use crate::git::STATUS;

/// What [`TaskGit::uncommitted`] found.
#[derive(Debug)]
pub(crate) struct Uncommitted {
    /// The changes as [`STATUS`] prints them, also those in submodules.
    pub(crate) changes: Vec<String>,
    /// The paths of the submodules, without those in other submodules.
    pub(crate) submodules: Vec<PathBuf>,
}

impl TaskGit {
    /// What is not committed in the worktree. What somebody has staged there or in a submodule
    /// counts too. Ignored files do not, but those in a submodule without a repository do,
    /// because nothing says which files it had.
    ///
    /// # Errors
    ///
    /// Fails if git fails, or if a submodule cannot be compared.
    pub(crate) fn uncommitted(&self) -> Result<Uncommitted, Error> {
        let status = self.git_with_its_index(&STATUS);
        let mut changes = status.args(["--ignore-submodules=dirty"]).entries()?;
        let entries = self.git_with_its_index(&["ls-files", "--stage", "-z"]);
        let entries = entries.text()?;
        let mut submodules = Vec::new();
        for (path, commit) in gitlinks(&entries) {
            let path = known_path(path)?;
            self.compare_submodule(path, commit, Compared::All, &mut changes)?;
            submodules.push(path.to_path_buf());
        }
        Ok(Uncommitted {
            changes,
            submodules,
        })
    }

    /// The files in the directory of the submodule at `path`, which has no `.git`, also ignored
    /// ones. The paths are relative to the worktree.
    pub(super) fn files_without_repository(&self, path: &Path) -> Result<Vec<PathBuf>, Error> {
        // There is no such index, so Git knows nothing about the submodule.
        let none = self.index.with_extension("none");
        let list = ["--literal-pathspecs", "ls-files", "--others", "-z", "--"];
        let list = self.git_in(&self.worktree, &none, list);
        Ok(paths(&list.args([path]).bytes()?))
    }

    /// The files whose staged content in the submodule at `path` is not that of its `commit`.
    /// Only the index and the objects of the repository in there are used.
    pub(super) fn staged_in(&self, path: &Path, commit: &str) -> Result<Vec<PathBuf>, Error> {
        let index = self.place_in(path, "index")?;
        let objects = self.place_in(path, "objects")?;
        let differs = [
            "diff-index",
            "--cached",
            "--name-only",
            "-z",
            "--ignore-submodules=dirty",
            commit,
        ];
        let differs = self.git_in_submodule(path, &index, &objects, &differs);
        Ok(paths(&differs.bytes()?))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use nook_test_support::{TempHome, TestRepo, write_executable};

    use super::*;
    use crate::error::describe;
    use crate::prepared::made::LeftOut;

    const ALLOW_FILES: [&str; 2] = ["-c", "protocol.file.allow=always"];

    /// A repository with the submodule `sub`, which has the submodule `inner`. Both are filled
    /// in, and the settings of both name a program that leaves a trace.
    struct Fixture {
        home: TempHome,
        repo: TestRepo,
    }

    impl Fixture {
        fn new() -> Self {
            let home = TempHome::new();
            let library = |name: &str| {
                let library = TestRepo::init(home.path().join(name));
                library.write("file", "x\n").write(".gitignore", "out/\n");
                library
            };
            let add = |repo: &TestRepo, library: &TestRepo, path: &str| {
                let library = library.path().to_str().unwrap();
                let add = ["submodule", "--quiet", "add", library, path];
                repo.git(&[&ALLOW_FILES[..], &add].concat());
            };
            let (inner, outer) = (library("inner"), library("outer"));
            inner.commit("a library");
            add(&outer, &inner, "inner");
            outer.commit("a library with another one");
            let repo = TestRepo::init(home.path().join("repo"));
            repo.set_user().write("code", "x\n");
            add(&repo, &outer, "sub");
            let fill_in = ["submodule", "--quiet", "update", "--init", "--recursive"];
            repo.git(&[&ALLOW_FILES[..], &fill_in].concat());
            repo.commit("initial commit");
            let fixture = Self { home, repo };
            for submodule in ["sub", "sub/inner"] {
                fixture.use_filter(submodule);
            }
            fixture
        }

        fn in_dir(&self, dir: &str, args: &[&str]) -> String {
            self.repo.git(&[&["-C", dir][..], args].concat())
        }

        /// A program that leaves a trace and then does what `then` says.
        fn program(&self, name: &str, then: &str) -> String {
            let program = self.home.path().join(name);
            let ran = self.home.path().join("ran");
            let script = format!("#!/bin/sh\ntouch '{}'\n{then}\n", ran.display());
            write_executable(&program, &script);
            program.to_str().unwrap().to_owned()
        }

        /// Lets Git fetch what is missing in the repository in `dir`, with a program that leaves
        /// a trace. It never reads its input, or Git and it would wait for each other.
        fn fetch_what_is_missing(&self, dir: &str) {
            let program = self.program("upload-pack", "exit 1");
            let url = self.home.path().join("outer");
            for (name, value) in [
                ("core.repositoryFormatVersion", "1"),
                ("extensions.partialClone", "origin"),
                ("remote.origin.url", url.to_str().unwrap()),
                ("remote.origin.uploadpack", &program),
            ] {
                self.in_dir(dir, &["config", name, value]);
            }
        }

        fn use_filter(&self, submodule: &str) {
            let program = self.program("filter", "cat");
            self.in_dir(submodule, &["config", "filter.agent.clean", &program]);
            let info = self.git_dir_of(submodule).join("info");
            fs::create_dir_all(&info).unwrap();
            fs::write(info.join("attributes"), "* filter=agent\n").unwrap();
        }

        fn git_dir_of(&self, submodule: &str) -> PathBuf {
            let git_dir = ["rev-parse", "--absolute-git-dir"];
            self.in_dir(submodule, &git_dir).into()
        }

        /// Whether the program ran since this was asked last.
        fn has_run(&self) -> bool {
            fs::remove_file(self.home.path().join("ran")).is_ok()
        }

        fn git(&self) -> TaskGit {
            TaskGit::open(self.repo.path(), self.home.path().join("index")).unwrap()
        }

        fn changes(&self) -> Vec<String> {
            let mut changes = self.git().uncommitted().unwrap().changes;
            changes.sort();
            changes
        }

        fn error(&self) -> String {
            describe(&self.git().uncommitted().unwrap_err())
        }

        /// Commits everything as after an agent.
        fn commit(&self) {
            let git = self.git();
            git.read("HEAD").unwrap();
            git.add_changes(&LeftOut::default()).unwrap();
            let commit = ["commit", "--quiet", "--allow-empty", "--message", "all"];
            git.git(commit).run().unwrap();
            git.publish_index().unwrap();
        }
    }

    /// Git needs the filter only for a file that still has its size.
    #[test]
    fn no_filter_of_a_submodule_runs_to_find_or_to_commit_changes() {
        let fixture = Fixture::new();
        for submodule in ["sub", "sub/inner"] {
            let file = format!("{submodule}/file");
            fixture.repo.write(&file, "y\n");
            fixture.has_run();

            assert_eq!(fixture.changes(), [format!(" M {file}")]);
            assert!(!fixture.has_run(), "{submodule}");
            fixture.commit();
            assert!(!fixture.has_run(), "{submodule}");

            fixture.repo.git(&["status"]);
            assert!(fixture.has_run(), "git alone runs it");
            fixture.repo.write(&file, "x\n");
        }
    }

    #[test]
    fn everything_that_would_be_lost_in_a_submodule_is_a_change() {
        let fixture = Fixture::new();
        let none = Vec::<String>::new();
        assert_eq!(fixture.changes(), none);
        for submodule in ["sub", "sub/inner"] {
            let path = |name: &str| format!("{submodule}/{name}");
            let (file, new) = (path("file"), path("new"));
            let repo = &fixture.repo;
            repo.write(path("out/built"), "x\n");
            assert_eq!(fixture.changes(), none, "it is ignored");

            repo.write(&file, "changed\n");
            assert_eq!(fixture.changes(), [format!(" M {file}")]);
            fixture.in_dir(submodule, &["add", "file"]);
            assert_eq!(fixture.changes(), [format!(" M {file}")], "it is said once");
            repo.write(&file, "x\n");
            assert_eq!(fixture.changes(), [format!("M  {file}")], "only staged");
            fixture.in_dir(submodule, &["reset", "--quiet"]);

            repo.delete(&file);
            assert_eq!(fixture.changes(), [format!(" M {file}")]);
            repo.write(&file, "x\n");

            repo.write(&new, "x\n");
            assert_eq!(fixture.changes(), [format!("?? {new}")]);
            fixture.in_dir(submodule, &["add", "new"]);
            assert_eq!(fixture.changes(), [format!("?? {new}")], "it is said once");
            repo.delete(&new);
            assert_eq!(fixture.changes(), [format!("M  {new}")], "only staged");
            fixture.in_dir(submodule, &["reset", "--quiet"]);
            assert_eq!(fixture.changes(), none);
        }
    }

    /// The commit can be nowhere else.
    #[test]
    fn another_commit_in_a_submodule_is_a_change_until_it_is_committed() {
        let fixture = Fixture::new();
        let commit = ["commit", "--quiet", "--allow-empty", "-m", "another one"];
        let identity = ["-c", "user.name=a", "-c", "user.email=a@example.com"];
        let commit = [&identity[..], &commit].concat();
        fixture.in_dir("sub/inner", &commit);
        assert_eq!(fixture.changes(), [" M sub/inner"]);
        fixture.in_dir("sub", &["update-index", "inner"]);
        fixture.in_dir("sub", &commit);
        assert_eq!(fixture.changes(), [" M sub", " M sub/inner"]);

        fixture.commit();

        assert_eq!(fixture.changes(), Vec::<String>::new());
        let head = fixture.in_dir("sub", &["rev-parse", "HEAD"]);
        assert_eq!(fixture.repo.git(&["rev-parse", "HEAD:sub"]), head);
    }

    /// As one that is not filled in, or whose `.git` is gone.
    #[test]
    fn every_file_in_a_submodule_without_a_repository_is_a_change() {
        let fixture = Fixture::new();
        let sub = fixture.repo.path().join("sub");
        fs::remove_dir_all(&sub).unwrap();
        fs::create_dir(&sub).unwrap();
        assert_eq!(fixture.changes(), Vec::<String>::new(), "it is empty");

        fixture.repo.write("sub/file", "x\n");
        fixture.repo.write("sub/.gitignore", "out/\n");
        fixture.repo.write("sub/out/built", "x\n");
        let files = ["?? sub/.gitignore", "?? sub/file", "?? sub/out/built"];
        assert_eq!(fixture.changes(), files);
    }

    #[test]
    fn a_submodule_that_cannot_be_compared_is_an_error_that_names_it() {
        for submodule in ["sub", "sub/inner"] {
            let fixture = Fixture::new();
            let says = format!("the submodule {submodule} could not be compared: ");
            let git_dir = fixture.git_dir_of(submodule);
            let pointer = fixture.repo.path().join(submodule).join(".git");
            let aside = fixture.home.path().join("aside");
            let breaks = |path: &Path, breaks: &dyn Fn()| {
                fs::rename(path, &aside).unwrap();
                breaks();
                let error = fixture.error();
                assert!(error.starts_with(&says), "{}: {error}", path.display());
                let _ = fs::remove_file(path);
                let _ = fs::remove_dir(path);
                fs::rename(&aside, path).unwrap();
                assert_eq!(fixture.changes(), Vec::<String>::new());
            };
            breaks(&git_dir, &|| {});
            breaks(&git_dir.join("objects"), &|| {});
            // Git alone would take the repository around it.
            breaks(&pointer, &|| fs::create_dir(&pointer).unwrap());
            let index = git_dir.join("index");
            breaks(&index, &|| fs::write(&index, "broken").unwrap());
        }
    }

    /// Nobody would look into such a submodule, because what Git prints is another path.
    #[test]
    fn a_submodule_whose_path_is_not_text_is_an_error() {
        let fixture = Fixture::new();
        let commit = fixture.repo.git(&["rev-parse", "HEAD:sub"]);
        let entry = fixture.home.path().join("entry");
        let line = [format!("160000 {commit}\t").as_bytes(), b"b\xffd\0"].concat();
        fs::write(&entry, line).unwrap();
        let script = "exec git update-index -z --index-info < \"$1\"";
        let mut add = std::process::Command::new("/bin/sh");
        add.args(["-c", script, "sh"]).arg(&entry);
        add.current_dir(fixture.repo.path());
        assert!(crate::spawn::output(&mut add).unwrap().status.success());

        let error = fixture.git().uncommitted().unwrap_err().to_string();

        assert_eq!(
            error,
            Error::non_utf8_path(Path::new("b\u{fffd}d")).to_string()
        );
    }

    #[test]
    fn a_commit_has_what_is_now_in_the_place_of_a_submodule() {
        let fixture = Fixture::new();
        let repo = &fixture.repo;
        let mode = || {
            fixture.commit();
            let entry = repo.git(&["ls-tree", "HEAD", "sub"]);
            entry.split(' ').next().unwrap().to_owned()
        };
        assert_eq!(mode(), "160000");
        let (sub, aside) = (repo.path().join("sub"), fixture.home.path().join("aside"));
        fs::rename(&sub, &aside).unwrap();
        repo.write("sub", "a file\n");
        assert_eq!(mode(), "100644");
        repo.delete("sub");
        fs::rename(&aside, &sub).unwrap();
        repo.git(&["reset", "--quiet", "HEAD~1"]);

        fs::remove_dir_all(&sub).unwrap();
        assert_eq!(mode(), "");
    }

    /// Git refuses a pathspec that names an ignored file.
    #[test]
    fn changes_are_committed_beside_a_submodule_in_an_ignored_directory() {
        let fixture = Fixture::new();
        let repo = &fixture.repo;
        repo.write(".gitignore", "vendor/\nsub\n");
        repo.write("vendor/ignored", "x\n");
        let library = fixture.home.path().join("inner");
        let add = ["submodule", "--quiet", "add", "--force"];
        let to = [library.to_str().unwrap(), "vendor/[a] library"];
        repo.git(&[&ALLOW_FILES[..], &add, &to].concat());
        repo.commit("add an ignored submodule");
        fixture.use_filter("vendor/[a] library");
        repo.write("code", "changed\n").write("new", "x\n");
        repo.write("vendor/[a] library/file", "y\n");
        fixture.has_run();

        fixture.commit();

        assert!(!fixture.has_run());
        repo.write("vendor/[a] library/file", "x\n");
        let changed = repo.git(&["diff", "--name-only", "HEAD~1", "HEAD"]);
        assert_eq!(changed, "code\nnew");
        assert_eq!(fixture.changes(), Vec::<String>::new());
    }

    /// Git fetches a commit that is missing in a repository that says so, with a program that
    /// its settings name.
    #[test]
    fn no_program_of_a_submodule_runs_to_find_those_in_it() {
        let fixture = Fixture::new();
        let mut git = fixture.git();
        git.remember_submodules().unwrap();
        assert_eq!(git.filled_in, ["sub", "sub/inner"].map(PathBuf::from));
        fixture.fetch_what_is_missing("sub");
        let missing = "c0de".repeat(10);
        let head = fixture.git_dir_of("sub").join("HEAD");
        fs::write(head, format!("{missing}\n")).unwrap();

        git.remember_submodules().unwrap();

        assert_eq!(git.filled_in, [PathBuf::from("sub")]);
        assert!(!fixture.has_run());
        let _ = crate::bases::has_commit(&fixture.repo.path().join("sub"), &missing);
        assert!(fixture.has_run(), "to look for the commit runs it");
    }

    /// The program can be one that never answers.
    #[test]
    fn nothing_is_fetched_for_a_submodule_also_if_the_repository_around_it_would() {
        let fixture = Fixture::new();
        fixture.fetch_what_is_missing(".");
        let missing = "c0de".repeat(10);
        let head = fixture.git_dir_of("sub").join("HEAD");
        fs::write(head, format!("{missing}\n")).unwrap();
        let entry = format!("160000,{missing},sub");
        fixture.repo.git(&["update-index", "--cacheinfo", &entry]);
        fixture.has_run();
        let mut git = fixture.git();

        git.remember_submodules().unwrap();
        assert!(!fixture.has_run());
        let error = fixture.error();
        assert!(!fixture.has_run());

        let says = "the submodule sub could not be compared: ";
        assert!(error.starts_with(says), "{error}");
        git.staged_in(Path::new("sub"), &missing).unwrap_err();
        assert!(!fixture.has_run());
        let _ = crate::bases::has_commit(fixture.repo.path(), &missing);
        assert!(fixture.has_run(), "to look for the commit runs it");
    }
}
