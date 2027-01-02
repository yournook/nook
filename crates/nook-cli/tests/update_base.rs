//! Protects `docs/task-model.md#updating-the-base-branch-here`.

mod common;

use std::fs;

use common::LONG;
use common::project::{FAKE, GitHubProject};
use nook_test_support::{TempHome, TestRepo, git, stdout_of, wait_until, write_executable};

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

#[test]
fn the_next_daemon_puts_back_the_files_of_an_update_in_which_this_one_was_killed() {
    for kills_git in ["", "kill -9 $PPID"] {
        let project = project();
        let head = project.repo.head();
        let lock = project.home.nook_dir().join("daemon.lock");
        let home = project.home.path().display();
        before_it_moves(
            &project,
            &format!(
                "cat code run dir/new > '{home}/seen'\nkill -9 $(cat '{}')\n{kills_git}\nexit 1",
                lock.display()
            ),
        );
        project.prints(&["status"]);
        project.refused(&["project", "update-base"]);
        let seen = fs::read_to_string(project.home.path().join("seen")).unwrap();
        assert_eq!(seen, "theirs\n".repeat(3), "Git had written the files");

        // This starts the next daemon.
        wait_until(LONG, || {
            let status = project.json(&["status", "--json"]);
            let git = project.repo.git(&["status", "--porcelain"]);
            let is_as_before = status["base"]["unfinished"].is_null() && git.is_empty();
            is_as_before.then_some(()).ok_or((status, git))
        });
        assert_eq!(project.repo.head(), head);
        assert!(!project.repo.path().join("dir").exists());

        fs::remove_file(project.repo.path().join(".git/hooks/reference-transaction")).unwrap();
        let said = project.prints(&["project", "update-base"]);
        assert_eq!(said, "Updated main with 1 commit\n");
    }
}

#[test]
fn the_status_has_a_command_for_each_file_that_an_update_has_left() {
    let project = project();
    before_it_moves(&project, "echo mine | tee code dir/new\nexit 1");
    let said = project.refused(&["project", "update-base"]);
    assert!(said.contains("because Git refused it"), "{said}");
    assert!(said.contains(": code, dir/new."), "{said}");

    let status = project.prints(&["status"]);
    let copies = project.home.nook_dir();
    let copies = copies.join("projects/app/update-base/copies");
    let (to, copy) = (project.repo.path().join("code"), copies.join("0"));
    let back = format!("cp -p '{}' '{}'", copy.display(), to.display());
    let expected = format!(
        "An update of main stopped halfway: 2 files need you\n  \
         code, this brings back what was there: {back}\n  \
         dir/new\n\
         `nook project update-base` tries again to put them back\n\
         the copies are in {}\n\
         main is 1 commit behind GitHub, as of ",
        copies.display()
    );
    assert!(status.starts_with(&expected), "{status}");
    let base = project.json(&["status", "--json"])["base"].take();
    let files = &base["unfinished"]["files"];
    assert_eq!(files[0]["back"], back);
    assert_eq!(files[1]["path"], "dir/new");

    let mut shell = std::process::Command::new("/bin/sh");
    let ran = shell.args(["-c", &back]).output().unwrap();
    assert!(ran.status.success(), "{}", stdout_of(&ran));
    fs::remove_dir_all(project.repo.path().join("dir")).unwrap();
    assert!(project.json(&["status", "--json"])["base"]["unfinished"].is_null());
    assert!(!copies.exists());
}
