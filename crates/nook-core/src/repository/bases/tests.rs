use nook_test_support::{TempHome, TestRepo};

use super::*;
use crate::repository::git::STARTS;

#[test]
fn a_commit_is_looked_for_with_git_only_after_something_was_deleted() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let commit = repo.write("code", "").commit("first");
    let git_dir = repo.path().join(".git");
    let asked = |commit: &str| {
        let before = STARTS.get();
        let has = has_commit_still(&git_dir, commit).unwrap();
        (has, STARTS.get() - before)
    };
    assert_eq!(asked(&"1".repeat(40)), (false, 1));
    assert_eq!(asked(&commit), (true, 1));
    assert_eq!(asked(&commit), (true, 0));

    let (dir, file) = commit.split_at(2);
    fs::remove_file(git_dir.join("objects").join(dir).join(file)).unwrap();
    assert_eq!(asked(&commit), (false, 1));
}
