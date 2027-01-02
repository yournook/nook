use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::time::Duration;

use nook_test_support::{TempHome, TestRepo};

use super::TaskGit;
use super::ignored::Ignored;
use crate::Error;
use crate::records::config::Worktree;
use crate::repository::prepared::made::LeftOut;

struct Fixture {
    home: TempHome,
    repo: TestRepo,
    worktree: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("file", "x\n").commit("initial commit");
        let worktree = home.path().join("worktree");
        repo.git(&["worktree", "add", "-q", worktree.to_str().unwrap()]);
        symlink("loop", home.path().join("loop")).unwrap();
        Self {
            home,
            repo,
            worktree,
        }
    }

    fn point_back_to(&self, path: &str) {
        let pointer = self.repo.path().join(".git/worktrees/worktree/gitdir");
        let path = self.home.path().join(path);
        fs::write(pointer, format!("{}\n", path.display())).unwrap();
    }

    fn find(&self) -> Result<(), Option<String>> {
        let gone = || Error::refused("gone");
        let index = self.home.path().join("index");
        let found = TaskGit::find(gone, self.repo.path(), &self.worktree, index);
        found.map(drop).map_err(|error| match error {
            Error::Refused { .. } => None,
            other => Some(other.to_string()),
        })
    }
}

#[test]
fn a_worktree_is_gone_if_it_is_missing_or_not_the_one_that_the_repository_knows() {
    let fixture = Fixture::new();
    fixture.find().unwrap();
    fs::create_dir(fixture.home.path().join("other")).unwrap();
    for elsewhere in ["other/.git", "none/.git"] {
        fixture.point_back_to(elsewhere);
        assert_eq!(fixture.find(), Err(None), "{elsewhere}");
    }
    fixture.point_back_to("worktree/.git");
    fixture.find().unwrap();

    fs::remove_dir_all(&fixture.worktree).unwrap();
    assert_eq!(fixture.find(), Err(None));
    fs::write(&fixture.worktree, "").unwrap();
    assert_eq!(fixture.find(), Err(None));
}

#[test]
fn a_worktree_is_not_gone_if_only_something_cannot_be_read() {
    let fixture = Fixture::new();
    let place = fixture.home.path().join("loop");
    let says = format!("could not use {}: ", place.display());
    fixture.point_back_to("loop/.git");
    let why = fixture.find().unwrap_err().unwrap();
    assert!(why.starts_with(&says), "{why}");
    fixture.point_back_to("worktree/.git");
    fixture.find().unwrap();

    let broken = Fixture {
        worktree: place,
        ..fixture
    };
    let why = broken.find().unwrap_err().unwrap();
    let says = format!(
        "the link {} cannot be followed: ",
        broken.worktree.display()
    );
    assert!(why.starts_with(&says), "{why}");
}

#[test]
fn a_worktree_of_another_repository_is_none_of_this_one() {
    let fixture = Fixture::new();
    let other = TestRepo::init(fixture.home.path().join("other"));
    other.write("file", "x\n").commit("initial commit");
    let gone = || Error::refused("gone");
    let index = fixture.home.path().join("index");
    let found = |repo: &TestRepo| {
        TaskGit::find(gone, repo.path(), &fixture.worktree, index.clone()).is_ok()
    };
    assert!(found(&fixture.repo));
    assert!(!found(&other));
}

/// Excluding each of thousands of paths would take Git minutes.
#[test]
fn only_what_is_new_is_named_if_something_is_left_out() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write(".gitignore", "*.o\nout/\n").write("code", "x");
    repo.write("out/tracked", "x").write("gen.o", "x");
    repo.write("a.o", "x");
    repo.git(&["add", "--force", "out/tracked"]);
    repo.commit("code");
    let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
    let ignored = git.ignored().unwrap();
    repo.git(&["add", "--force", "gen.o"]);
    repo.commit("committed by somebody");
    repo.delete(".gitignore");
    let new = [":(top)x", "[a]*", "a b", "dir/new"];
    for path in new.iter().chain(&["gen.o", "a.o", "out/new"]) {
        repo.write(path, "new");
    }
    let settings = Worktree {
        base: None,
        setup: None,
        setup_timeout: Duration::ZERO,
        copy: Vec::new(),
        shared: Vec::new(),
    };
    let left_out = LeftOut::new(&settings, None, ignored);
    git.read("HEAD").unwrap();

    let named = git.new_besides(&left_out).unwrap().unwrap();
    git.add_changes(&left_out).unwrap();
    git.publish_index().unwrap();

    assert_eq!(named, new);
    let staged = repo.git(&["diff", "--cached", "--name-only", "-z"]);
    let staged: Vec<_> = staged.split_terminator('\0').collect();
    assert_eq!(staged, [&[".gitignore"], &new[..]].concat());
    let differing = repo.git(&["diff", "--name-only"]);
    assert_eq!(differing, "gen.o", "Git has to see it");

    let nothing = LeftOut::new(&settings, None, Ignored::default());
    assert_eq!(git.new_besides(&nothing).unwrap(), None);
}
