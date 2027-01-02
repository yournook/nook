//! An update that left files behind. Protects `docs/task-model.md#updating-the-base-branch-here`.

use std::fs::File;

use nook_protocol::base::{BaseRefusal, WhyNotUpdated};
use nook_test_support::write_executable;
use tokio::join;

use super::*;
use crate::service::scheduler::base::LOOKS_FOR_GIT;

const NOTHING: [&str; 0] = [];

/// Runs once Git has written the files of an update, which then fails.
fn while_git_fails(on: &OnGitHub, script: &str) {
    let hook = on.app.repo.path().join(".git/hooks/reference-transaction");
    write_executable(&hook, &format!("#!/bin/sh\n{script}\nexit 1\n"));
}

fn read(on: &OnGitHub) -> String {
    fs::read_to_string(on.app.repo.path().join("code")).unwrap()
}

/// The files in the status.
async fn named(on: &OnGitHub) -> Vec<String> {
    let status = on.app.scheduler.base_status(&on.app.project).await.unwrap();
    let files = status.unfinished.into_iter().flat_map(|left| left.files);
    files.map(|file| file.path).collect()
}

/// `code` is as somebody else has changed it, and the update is over.
async fn halfway() -> OnGitHub {
    let on = OnGitHub::new();
    on.others_push("code", "theirs\n");
    while_git_fails(&on, "echo mine > code");
    let why = on.update().await.unwrap_err().why;
    assert!(
        matches!(&why, WhyNotUpdated::Unfinished { said: Some(_), .. }),
        "{why:?}"
    );
    on
}

#[tokio::test]
async fn the_status_names_what_is_left_until_the_person_has_solved_it() {
    let on = halfway().await;
    for _ in 0..2 {
        assert_eq!(named(&on).await, ["code"]);
    }
    on.app.repo.write("code", "base\n");
    assert_eq!(named(&on).await, NOTHING);
    on.app.repo.write("code", "mine\n");
    assert_eq!(
        named(&on).await,
        NOTHING,
        "that is a change of the person now"
    );
}

/// This needs no GitHub, and its answer would only keep the person waiting.
#[tokio::test]
async fn an_update_first_puts_back_what_an_earlier_one_has_left() {
    let on = halfway().await;
    on.is_offline();
    let BaseRefusal { branch, why } = on.update().await.unwrap_err();
    assert_eq!(branch, "main");
    assert!(
        matches!(&why, WhyNotUpdated::Unfinished { said: None, .. }),
        "{why:?}"
    );
    assert_eq!(read(&on), "mine\n");

    // As Git has written it.
    on.app.repo.write("code", "theirs\n");
    let why = on.update().await.unwrap_err().why;
    assert!(matches!(&why, WhyNotUpdated::NoAnswer { .. }), "{why:?}");
    assert_eq!(read(&on), "base\n");
    assert_eq!(named(&on).await, NOTHING);
}

#[tokio::test]
async fn what_an_update_changes_while_it_runs_is_not_left() {
    let on = OnGitHub::new();
    on.others_push("code", "theirs\n");
    let home = on.app.home.path().display();
    let stays = wait_until_exists(&format!("'{home}/go'"));
    while_git_fails(
        &on,
        &format!("grep -q theirs code || exit 0\n: > '{home}/runs'\n{stays}"),
    );
    let (update, ()) = join!(on.update(), async {
        let runs = on.app.home.path().join("runs");
        until("Git has written the files", || runs.exists()).await;
        assert_eq!(read(&on), "theirs\n");
        assert_eq!(named(&on).await, NOTHING);
        fs::write(on.app.home.path().join("go"), "").unwrap();
    });
    assert!(matches!(update.unwrap_err().why, WhyNotUpdated::Git { .. }));
    assert_eq!(read(&on), "base\n");
}

#[tokio::test]
async fn a_daemon_that_starts_waits_for_a_git_that_still_runs_and_puts_its_files_back() {
    let on = halfway().await;
    on.app.repo.write("code", "theirs\n");
    let dir = on.app.home.nook_dir().join("projects/app/update-base");
    let git = File::open(dir.join("said")).unwrap();
    git.lock().unwrap();

    pause();
    let mut finishes = tokio::spawn(on.app.scheduler.clone().finish_updates());
    let ends = timeout(LOOKS_FOR_GIT * 3, &mut finishes).await;
    ends.expect_err("Git still runs");
    resume();
    assert_eq!(read(&on), "theirs\n");
    assert_eq!(named(&on).await, ["code"]);
    drop(git);
    finishes.await.unwrap();
    assert_eq!(read(&on), "base\n");
    assert!(!dir.exists());
}

/// Nobody can read the record, so trying again and again would not help.
#[tokio::test]
async fn a_daemon_that_starts_gives_up_if_something_is_left_or_cannot_be_read() {
    let on = halfway().await;
    on.app.scheduler.clone().finish_updates().await;
    assert_eq!(read(&on), "mine\n");
    assert_eq!(named(&on).await, ["code"]);

    let dir = on.app.home.nook_dir().join("projects/app/update-base");
    fs::write(dir.join("record.json"), "{}").unwrap();
    on.app.scheduler.clone().finish_updates().await;
    assert!(dir.join("copies").exists());
}
