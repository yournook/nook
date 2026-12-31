use nook_test_support::{TempHome, TestRepo};

use super::{There, or_how_to_close, what_is_there};
use crate::Error;
use crate::records::store::fixture::{Fixture, created};
use crate::records::task::TaskState;
use crate::records::task::samples::task;

#[test]
fn only_a_worktree_that_was_refused_and_has_no_branch_is_to_be_switched_back() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "one").commit("one");
    let mut task = task(TaskState::Passed);
    task.worktree = home.path().join("worktree");
    let worktree = task.worktree.to_str().unwrap();
    repo.git(&["worktree", "add", "-q", "-b", &task.branch, worktree]);
    let told = |error| or_how_to_close(error, repo.path(), &task).to_string();
    assert_eq!(told(Error::refused("a copy")), "a copy");

    repo.git(&["-C", worktree, "switch", "-q", "--detach"]);
    let refused = told(Error::refused("no branch"));
    let begins = "no branch; finish or abort what is in progress there";
    assert!(refused.starts_with(begins), "{refused}");
    assert_eq!(told(Error::other("a full disk")), "a full disk");
}

/// A task that ended before it got one can find a directory of somebody else in its place.
#[test]
fn a_directory_that_nook_did_not_make_is_not_the_worktree_of_the_task() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "one").commit("one");
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let mut task = store.create_task(|_| created("nook/1")).unwrap();
    task.worktree = home.path().join("worktree");
    std::fs::create_dir(&task.worktree).unwrap();
    let history = store.history(task.id).unwrap();
    let there = || what_is_there(repo.path(), &task, &history).unwrap();
    assert!(matches!(there(), There::Nothing));

    let worktree = task.worktree.to_str().unwrap();
    repo.git(&["worktree", "add", "-q", "-b", &task.branch, worktree]);
    assert!(matches!(there(), There::Worktree));
}
