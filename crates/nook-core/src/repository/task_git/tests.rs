//! Tests of finding the worktree of a task again.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use nook_test_support::{TempHome, TestRepo};

use super::TaskGit;
use crate::Error;

/// A repository and a worktree of it.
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
        // It cannot be followed, also by root, and is not missing either.
        symlink("loop", home.path().join("loop")).unwrap();
        Self {
            home,
            repo,
            worktree,
        }
    }

    /// Writes where the repository says that `.git` of the worktree is: at `path` in the home.
    fn point_back_to(&self, path: &str) {
        let pointer = self.repo.path().join(".git/worktrees/worktree/gitdir");
        let path = self.home.path().join(path);
        fs::write(pointer, format!("{}\n", path.display())).unwrap();
    }

    /// Why the worktree is not found, if so. `None` in it is that it is certainly gone.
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

/// Whoever is told that it is gone gives up for good.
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
