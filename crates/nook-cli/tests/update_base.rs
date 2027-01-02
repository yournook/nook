//! Protects `docs/task-model.md#updating-the-base-branch-here`.

mod common;

use std::fs;

use common::LONG;
use common::project::Project;
use nook_test_support::{
    FakeGitHub, TempHome, git, run_until_stopped, wait_until, write_executable,
};

const SETTINGS: &str = "[[agent]]\nname = \"fake\"\ncommand = \"true\"\n\
                        [[gate]]\nname = \"test\"\ncommand = \"true\"\n";

/// Git has written the files, and its hook goes on, when the daemon is killed.
#[test]
fn the_next_daemon_puts_back_what_an_update_had_changed_when_it_was_killed() {
    let home = TempHome::new();
    let github = FakeGitHub::new(home.path());
    let project = Project::create(home, &[("code", "ours\n")], SETTINGS);
    github.be_origin_of(&project.repo);
    let others = project.path("others");
    let remote = github.repository();
    git(
        project.home.path(),
        &["clone", "-q", &remote.display().to_string(), "others"],
    );
    fs::write(others.join("code"), "theirs\n").expect("the file should be written");
    fs::write(others.join("new"), "theirs\n").expect("the file should be written");
    git(&others, &["add", "."]);
    let commit = [
        "-c",
        "user.name=a",
        "-c",
        "user.email=a@example.com",
        "commit",
    ];
    git(&others, &[&commit[..], &["-qm", "theirs"]].concat());
    git(&others, &["push", "-q", "origin", "main"]);
    let hook = project.repo.path().join(".git/hooks/reference-transaction");
    let runs = project.path("runs");
    let script = format!(
        "#!/bin/sh\ntest \"$1\" = prepared && grep -q refs/heads/main || exit 0\n\
         : > '{}'\n{}\n",
        runs.display(),
        run_until_stopped()
    );
    write_executable(&hook, &script);

    let mut update = project.command(&["project", "update-base"]);
    let mut update = update.spawn().expect("nook should run");
    project.wait_for_file("runs");
    project.kill_daemon();
    update.wait().expect("nook should end");
    let code = project.repo.path().join("code");
    let read = || fs::read_to_string(&code).expect("the file should be read");
    assert_eq!(read(), "theirs\n");
    fs::remove_file(hook).expect("the hook should be deleted");

    project.nook(&["status"], 0);

    let kept = project.home.nook_dir().join("projects/app/update-base");
    wait_until(LONG, || {
        if kept.exists() {
            Err("it is there")
        } else {
            Ok(())
        }
    });
    assert_eq!(read(), "ours\n");
    assert_eq!(project.repo.git(&["status", "--porcelain"]), "");

    project.nook(&["project", "update-base"], 0);
    assert_eq!(read(), "theirs\n");
    assert_eq!(project.repo.git(&["status", "--porcelain"]), "");
}
