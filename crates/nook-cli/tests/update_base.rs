//! Protects `docs/task-model.md#updating-the-base-branch-here`.

mod common;

use std::fs;

use common::LONG;
use common::project::{FAKE, GitHubProject};
use nook_test_support::{TempHome, TestRepo, git, wait_until, write_executable};

/// GitHub has other versions of `code` and `run`, and a new file.
fn project() -> GitHubProject {
    let files = [("code", "ours\n"), ("run", "ours\n")];
    let project = GitHubProject::create(TempHome::new(), &files, FAKE);
    let remote = project.github.repository();
    let home = project.home.path();
    git(home, &["clone", "-q", remote.to_str().unwrap(), "others"]);
    let others = TestRepo::at(home.join("others"));
    others.set_user();
    others.write("code", "theirs\n").write("run", "theirs\n");
    others.write("dir/new", "theirs\n").commit("theirs");
    others.git(&["push", "-q", "origin", "HEAD:main"]);
    project
}

/// Runs the script once Git has written the files of the update, and is about to move the branch.
fn before_it_moves(project: &GitHubProject, script: &str) {
    let hook = project.repo.path().join(".git/hooks/reference-transaction");
    let text = format!(
        "#!/bin/sh\nif test \"$1\" = prepared && grep -q refs/heads/main\nthen\n{script}\nfi\n"
    );
    write_executable(&hook, &text);
}

/// Git goes on without the daemon. If it is killed too, the next update goes on with the files that
/// are there.
#[test]
fn an_update_in_which_the_daemon_is_killed_ends_as_one_without_it() {
    for (kills_git, is_moved) in [("", true), ("kill -9 $PPID", false)] {
        let project = project();
        let head = project.repo.head();
        let lock = project.home.nook_dir().join("daemon.lock");
        before_it_moves(
            &project,
            &format!("kill -9 $(cat '{}')\n{kills_git}", lock.display()),
        );
        project.prints(&["status"]);
        project.refused(&["project", "update-base"]);
        let read = |file: &str| fs::read_to_string(project.repo.path().join(file)).unwrap();
        assert_eq!(
            [read("code"), read("run"), read("dir/new")],
            ["theirs\n"; 3]
        );
        fs::remove_file(project.repo.path().join(".git/hooks/reference-transaction")).unwrap();
        if is_moved {
            wait_until(LONG, || {
                let now = project.repo.head();
                (now != head).then_some(()).ok_or(now)
            });
        } else {
            assert_eq!(project.repo.head(), head);
            // Git has left its locks, and says so.
            for lock in ["refs/heads/main.lock", "HEAD.lock"] {
                fs::remove_file(project.repo.path().join(".git").join(lock)).unwrap();
            }
            // This starts the next daemon.
            let said = project.prints(&["project", "update-base"]);
            assert_eq!(said, "Updated main with 1 commit\n");
        }
        assert_eq!(project.repo.git(&["status", "--porcelain"]), "");
    }
}
