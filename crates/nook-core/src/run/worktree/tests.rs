use std::fs;
use std::thread;
use std::time::Duration;

use nook_test_support::{TempHome, TestRepo};

use super::*;

#[test]
fn what_git_does_not_remove_on_purpose_stays() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "x").commit("a commit");
    let locked = home.path().join("locked");
    repo.git(&["worktree", "add", "-q", locked.to_str().unwrap()]);
    repo.git(&["worktree", "lock", locked.to_str().unwrap()]);
    let unknown = home.path().join("unknown");
    fs::create_dir(&unknown).unwrap();
    fs::write(unknown.join("file"), "x").unwrap();

    for worktree in [locked, unknown] {
        remove_listed(repo.path(), &["--force"], &worktree, None).unwrap_err();
        assert!(worktree.join("file").exists(), "{}", worktree.display());
    }
}

#[test]
fn the_main_worktree_is_not_looked_for_while_another_one_is_half_made() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "x").commit("a commit");
    repo.git(&["worktree", "add", "-q", "--detach", "../other"]);
    let git_dir = repo.path().join(".git");
    // Git has just created this file, and writes into it next.
    let half_made = git_dir.join("worktrees/other/commondir");
    let whole = fs::read(&half_made).unwrap();
    let path = home.path().join("lock");
    let lock = ProjectLock::acquire(&path).unwrap();
    fs::write(&half_made, "").unwrap();
    let list = git(&git_dir, ["worktree", "list"]).text();
    list.expect_err("Git does not read what is half made");

    let found = thread::scope(|scope| {
        let found = scope.spawn(|| main_worktree(&path, &git_dir));
        // Without the lock, it would fail within this time.
        thread::sleep(Duration::from_millis(300));
        assert!(!found.is_finished());
        fs::write(&half_made, whole).unwrap();
        drop(lock);
        found.join().unwrap()
    });

    assert_eq!(found.unwrap(), repo.path().canonicalize().unwrap());
}
