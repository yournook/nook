use std::fs;

use nook_test_support::{TempHome, TestRepo};

use super::{PAUSES, until_whole};
use crate::repository::git::git;

#[test]
fn git_is_asked_again_until_a_new_worktree_is_whole_or_for_a_moment() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "x").commit("a commit");
    repo.git(&["worktree", "add", "-q", "--detach", "../made"]);
    let entry = repo.path().join(".git/worktrees/made");
    let no_commit = format!("{}\n", "0".repeat(40));
    let list = ["worktree", "list"];
    let commits = ["rev-list", "--all"];
    for (file, begun, args, says) in [
        ("commondir", "", list, "made/commondir"),
        (
            "HEAD",
            &no_commit,
            commits,
            "bad object worktrees/made/HEAD",
        ),
    ] {
        let file = entry.join(file);
        let whole = fs::read(&file).unwrap();
        for whole_after in [Some(2), None] {
            fs::write(&file, begun).unwrap();
            let mut pauses = Vec::new();
            let ask = || git(repo.path(), args).output();
            let output = until_whole(ask, |wait| {
                pauses.push(wait);
                if Some(pauses.len()) == whole_after {
                    fs::write(&file, &whole).unwrap();
                }
                true
            });
            let output = output.unwrap();
            let said = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.success(), whole_after.is_some(), "{said}");
            assert_eq!(pauses, PAUSES[..whole_after.unwrap_or(PAUSES.len())]);
            assert!(whole_after.is_some() || said.contains(says), "{said}");
        }
        fs::write(&file, &whole).unwrap();
    }
}

/// Whoever waits for the answer would wait for all pauses.
#[test]
fn git_is_not_asked_again_if_it_fails_for_another_reason() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let ask = || git(repo.path(), ["rev-parse", "--verify", "none"]).output();
    let output = until_whole(ask, |_| panic!("no worktree is half made"));
    assert!(!output.unwrap().status.success());
}
