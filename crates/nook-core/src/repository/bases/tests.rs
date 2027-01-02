use nook_test_support::{TempHome, TestRepo};

use super::*;
use crate::repository::git::STARTS;

#[test]
fn a_commit_that_is_deleted_or_comes_back_is_noticed_and_otherwise_no_git_starts() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.set_user();
    let commit = repo.write("code", "base\n").commit("initial commit");
    let repo = repo.path().join(".git");
    let has = |commit: &str| has_commit_still(&repo, commit).unwrap();
    let unknown = "1234567890123456789012345678901234567890";
    assert_eq!([has(unknown), has(unknown)], [false, false]);
    assert!(has(&commit));
    let began = STARTS.get();
    assert!(has(&commit));
    assert_eq!(STARTS.get(), began);

    let object = repo.join("objects").join(&commit[..2]).join(&commit[2..]);
    let away = home.path().join("object");
    fs::rename(&object, &away).unwrap();
    assert_eq!([has(&commit), has(&commit)], [false, false]);
    fs::rename(&away, &object).unwrap();
    assert!(has(&commit));
}
