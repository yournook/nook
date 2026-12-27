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
    std::fs::create_dir(&unknown).unwrap();
    std::fs::write(unknown.join("file"), "x").unwrap();

    for worktree in [locked, unknown] {
        remove_listed(repo.path(), &["--force"], &worktree, None).unwrap_err();
        assert!(worktree.join("file").exists(), "{}", worktree.display());
    }
}
