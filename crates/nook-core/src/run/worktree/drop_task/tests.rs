use nook_test_support::{TempHome, TestRepo};

use super::or_how_to_close;
use crate::Error;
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
    // This can pass by itself.
    assert_eq!(told(Error::other("a full disk")), "a full disk");
}
