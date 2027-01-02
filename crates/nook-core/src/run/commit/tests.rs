use nook_test_support::{TempHome, TestRepo};

use super::tells_to_skip_ci;
use crate::repository::task_git::TaskGit;

#[test]
fn only_what_the_task_brings_can_keep_github_from_checking_it() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.set_user();
    let before = repo.write("a", "1\n").commit("Begin");
    let start = repo.write("a", "2\n").commit("Of somebody else [skip ci]");
    let commit = repo.write("a", "3\n").commit("Fix it");
    let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
    let most = 1000;
    assert!(!tells_to_skip_ci(&git, &start, &commit, most).unwrap());
    assert!(tells_to_skip_ci(&git, &before, &commit, most).unwrap());

    // The message has a line feed and a NUL at its end.
    let length = "Fix it".len() + 2;
    assert!(!tells_to_skip_ci(&git, &start, &commit, length + 1).unwrap());
    assert!(tells_to_skip_ci(&git, &start, &commit, length).unwrap());
}
