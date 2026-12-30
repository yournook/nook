use std::fs;

use nook_test_support::{TempHome, TestRepo};

use super::*;
use crate::records::task::samples::task;

/// An agent can leave a process that writes to the `.git` of its worktree at any time.
#[test]
fn an_opened_worktree_stays_that_of_the_task_if_its_git_file_leads_elsewhere_then() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let commit = repo.write("file", "x\n").commit("one");
    let mut task = task(TaskState::Failed);
    task.worktree = home.path().join("worktree");
    let worktree = task.worktree.to_str().unwrap();
    repo.git(&["worktree", "add", "-q", "-b", &task.branch, worktree]);
    let other = TestRepo::init(home.path().join("other"));
    other.set_user();
    let others = other.write("file", "y\n").commit("two");
    let mut history = History::default();
    history.base_commit = Some(commit.clone());
    history.readiness = Readiness::Ready;
    let open = || history.open_worktree(repo.path(), &task, home.path().join("index"));

    let Opened::Worktree { base_commit, git } = open().unwrap() else {
        panic!("the worktree is there");
    };
    let pointer = format!("gitdir: {}\n", other.path().join(".git").display());
    fs::write(task.worktree.join(".git"), pointer).unwrap();

    assert_eq!(base_commit, commit);
    assert_eq!(git.head().unwrap(), commit);
    assert_ne!(commit, others);
    // Whoever opens it now is told.
    let error = open().unwrap_err().to_string();
    assert!(
        error.contains("no longer a worktree of this repository"),
        "{error}"
    );
}
