//! A repository with submodules whose settings name a program, as an agent can leave them.

use std::fs;
use std::path::PathBuf;

use nook_test_support::{TempHome, TestRepo, write_executable};

use super::TaskGit;
use crate::repository::prepared::made::LeftOut;
use crate::system::error::describe;

/// Lets Git take a submodule from a directory.
pub(crate) const ALLOW_FILES: [&str; 2] = ["-c", "protocol.file.allow=always"];

/// The submodule of the repository and the one in it.
pub(crate) const SUBMODULES: [&str; 2] = ["sub", "sub/inner"];

/// A repository with the submodule `sub`, which has the submodule `inner`. Both are filled
/// in, and the settings of both name a program that leaves a trace.
pub(crate) struct Fixture {
    pub(crate) home: TempHome,
    pub(crate) repo: TestRepo,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let (home, _) = TempHome::copy_of(&["repository with submodules"], Self::fill);
        let repo = TestRepo::at(home.path().join("repo"));
        let fixture = Self { home, repo };
        // Not before the copy, whose files Git looks at with the filter.
        for submodule in SUBMODULES {
            fixture.use_filter(submodule);
        }
        fixture
    }

    fn fill() -> TempHome {
        let home = TempHome::new();
        let library = |name: &str| {
            let library = TestRepo::init(home.path().join(name));
            library.write("file", "x\n").write(".gitignore", "out/\n");
            library
        };
        // The path of the home must not be in a commit, see `TempHome::copy_of`.
        let add = |repo: &TestRepo, library: &str, path: &str| {
            let add = ["submodule", "--quiet", "add", library, path];
            repo.git(&[&ALLOW_FILES[..], &add].concat());
        };
        let (inner, outer) = (library("inner"), library("outer"));
        inner.commit("a library");
        add(&outer, "../inner", "inner");
        outer.commit("a library with another one");
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user().write("code", "x\n");
        add(&repo, "../outer", "sub");
        let fill_in = ["submodule", "--quiet", "update", "--init", "--recursive"];
        repo.git(&[&ALLOW_FILES[..], &fill_in].concat());
        repo.commit("initial commit");
        home
    }

    pub(crate) fn in_dir(&self, dir: &str, args: &[&str]) -> String {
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
    pub(crate) fn fetch_what_is_missing(&self, dir: &str) {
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

    pub(crate) fn use_filter(&self, submodule: &str) {
        let program = self.program("filter", "cat");
        self.in_dir(submodule, &["config", "filter.agent.clean", &program]);
        let info = self.git_dir_of(submodule).join("info");
        fs::create_dir_all(&info).unwrap();
        fs::write(info.join("attributes"), "* filter=agent\n").unwrap();
    }

    pub(crate) fn git_dir_of(&self, submodule: &str) -> PathBuf {
        let git_dir = ["rev-parse", "--absolute-git-dir"];
        self.in_dir(submodule, &git_dir).into()
    }

    /// Whether the program ran since this was asked last.
    pub(crate) fn has_run(&self) -> bool {
        fs::remove_file(self.home.path().join("ran")).is_ok()
    }

    pub(crate) fn git(&self) -> TaskGit {
        TaskGit::open(self.repo.path(), self.home.path().join("index")).unwrap()
    }

    pub(crate) fn changes(&self) -> Vec<String> {
        let mut changes = self.git().uncommitted().unwrap().changes;
        changes.sort();
        changes
    }

    pub(crate) fn error(&self) -> String {
        describe(&self.git().uncommitted().unwrap_err())
    }

    /// Makes a commit with no other files in `submodule`, and returns it.
    pub(crate) fn commit_in(&self, submodule: &str) -> String {
        let identity = ["-c", "user.name=a", "-c", "user.email=a@example.com"];
        let commit = ["commit", "--quiet", "--allow-empty", "-m", "another one"];
        self.in_dir(submodule, &[&identity[..], &commit].concat());
        self.in_dir(submodule, &["rev-parse", "HEAD"])
    }

    /// Commits everything as after an agent.
    pub(crate) fn commit(&self) {
        let git = self.git();
        git.read("HEAD").unwrap();
        git.add_changes(&LeftOut::default()).unwrap();
        let commit = ["commit", "--quiet", "--allow-empty", "--message", "all"];
        git.git(commit).run().unwrap();
        git.publish_index().unwrap();
    }

    /// The mode and the object that the last commit has at `path`, or nothing.
    pub(crate) fn committed(&self, path: &str) -> String {
        let format = "--format=%(objectmode) %(objectname)";
        self.repo
            .git(&["--literal-pathspecs", "ls-tree", format, "HEAD", path])
    }
}
