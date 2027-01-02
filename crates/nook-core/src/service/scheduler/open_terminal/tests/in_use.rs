//! What ends a terminal, and what waits for one.

use nook_test_support::test_is_there;
use rustix::process::{Pid, Signal, kill_process};
use tokio::sync::Notify;

use super::*;

async fn hears(woken: &Notify) -> bool {
    timeout(Duration::from_mins(10), woken.notified())
        .await
        .is_ok()
}

async fn has_heard(woken: &Notify) -> bool {
    timeout(Duration::ZERO, woken.notified()).await.is_ok()
}

/// Protects `docs/terminal-ui/terminal.md#when-nook-waits-for-it`.
#[tokio::test]
async fn the_worktree_stays_while_the_shell_works_in_it() {
    let terminals = Terminals::with_shell(DO_NOTHING, "/bin/bash").await;
    let of = terminals.of_task();
    terminals.try_open(&of).await.unwrap();
    drop(terminals.types(&of, "true").await);
    let client = terminals.attach(&of).await;
    let test_is_there = test_is_there();
    let loops = format!("while {test_is_there}; do echo > \"$HOME/loops\"; done\n");
    client.keyboard.send(loops.into_bytes()).await;
    drop(client);
    let loops = terminals.app.home.path().join("loops");
    until("it loops", || loops.exists()).await;

    let refused = terminals.clean().await.unwrap_err();
    assert!(refused.contains("bash runs in its terminal; "), "{refused}");
    assert!(terminals.is_open(&of));
    terminals.close(&of).await;
}

/// Otherwise a program could write in the worktree while it goes.
#[tokio::test]
async fn the_shell_ends_before_the_worktree_goes_and_also_if_that_is_gone_already() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let home = terminals.app.home.path();
    let traps = "trap 'test -e .git && echo > ~/was-there; exit' HUP; echo > ~/helper-runs";
    let helper = format!("{traps}; {} & wait\n", run_until_stopped());
    fs::write(home.join("helper"), helper).unwrap();
    fs::write(home.join(".profile"), "sh ~/helper &\n").unwrap();
    let of = terminals.of_task();
    terminals.try_open(&of).await.unwrap();
    until("the helper runs", || home.join("helper-runs").exists()).await;
    terminals.clean().await.unwrap();
    assert!(home.join("was-there").exists());
    assert!(!terminals.is_open(&of));

    let terminals = Terminals::new(DO_NOTHING).await;
    let of = terminals.of_task();
    terminals.try_open(&of).await.unwrap();
    fs::remove_dir_all(terminals.task().worktree).unwrap();
    terminals.clean().await.unwrap();
    assert!(!terminals.is_open(&of));
}

#[tokio::test]
async fn a_new_shell_opens_only_once_the_last_one_is_over() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let of = terminals.of_task();
    terminals.try_open(&of).await.unwrap();
    let last = terminals.shell(&of);
    last.stop();

    assert!(!terminals.try_open(&of).await.unwrap().was_open);

    let is_over = timeout(Duration::ZERO, last.until_over()).await;
    assert!(is_over.is_ok());
    assert!(!Arc::ptr_eq(&last, &terminals.shell(&of)));
}

#[tokio::test]
async fn what_waits_for_a_terminal_goes_on_once_the_last_one_leaves_or_the_shell_ends() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let of = terminals.of_task();
    terminals.try_open(&of).await.unwrap();
    let inner = &terminals.app.scheduler.0;
    while has_heard(&inner.to_start).await {}
    while has_heard(&inner.to_push).await {}

    let (one, other) = (terminals.attach(&of).await, terminals.attach(&of).await);
    drop(one);
    assert_eq!(terminals.shell(&of).state().unwrap().clients, 1);
    assert!(!has_heard(&inner.to_start).await);
    drop(other);
    assert!(hears(&inner.to_start).await && hears(&inner.to_push).await);

    terminals.close(&of).await;
    assert!(has_heard(&inner.to_start).await && has_heard(&inner.to_push).await);
}

#[tokio::test]
async fn what_waits_for_a_program_that_nobody_watches_goes_on_once_it_has_ended() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let of = terminals.of_task();
    terminals.try_open(&of).await.unwrap();
    let client = terminals.runs_a_program(&of).await;
    let inner = &terminals.app.scheduler.0;
    while has_heard(&inner.to_start).await {}
    drop(client);
    pause();
    let waits = timeout(Duration::from_mins(5), inner.to_start.notified()).await;
    assert!(waits.is_err(), "it runs");
    let id = fs::read_to_string(terminals.app.home.path().join("program-id"));
    let id = id.unwrap().trim().parse().unwrap();
    kill_process(Pid::from_raw(id).unwrap(), Signal::KILL).unwrap();
    assert!(hears(&inner.to_start).await);
    resume();
}

/// Otherwise one that opens meanwhile would stay, without a project.
#[tokio::test]
async fn no_terminal_opens_in_a_project_while_it_is_removed() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let (scheduler, project) = (&terminals.app.scheduler, terminals.app.project.clone());
    let of = [terminals.of_clone(), terminals.of_task()];
    terminals.try_open(&of[1]).await.unwrap();
    let held = scheduler.blocking(move |this| this.hold_terminals(&project));
    let held = held.await.unwrap();
    for of in &of {
        let seat = scheduler.0.terminals.seat(of);
        assert!(seat.try_alone().is_none(), "{of:?}");
    }
    let shells: Vec<_> = { held.iter() }
        .filter_map(|held| held.shell.clone())
        .collect();
    assert_eq!(shells.len(), 1);
    drop(held);
    terminals.close(&of[1]).await;
}

/// If this daemon is killed, the next one finds what goes on in the terminal by it.
#[tokio::test]
async fn a_terminal_has_a_record_until_nothing_runs_in_it_anymore() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let (of, records) = (terminals.of_task(), terminals.app.nook.terminals());
    terminals.try_open(&of).await.unwrap();
    let files = files_in(&records);
    let [record] = files.as_slice() else {
        panic!("{files:?}");
    };
    let started: ProcessGroupStarted = serde_json::from_slice(&fs::read(record).unwrap()).unwrap();
    assert_eq!(*record, terminals.app.nook.terminal_record(started.pgid));
    assert_eq!(started.boot_id, boot_id().unwrap());
    assert!(started.leader_started.is_some() && started.mark.is_some());
    terminals.close(&of).await;
    assert_eq!(files_in(&records), [""; 0].map(PathBuf::from));
}

#[tokio::test]
async fn no_terminal_opens_without_a_record() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let of = terminals.of_task();
    fs::write(terminals.app.nook.terminals(), "not a directory").unwrap();
    fs::write(
        terminals.app.home.path().join(".profile"),
        script_of_a_program(),
    )
    .unwrap();
    let refused = terminals.try_open(&of).await.unwrap_err();
    assert!(refused.contains("could not write"), "{refused}");
    assert!(!terminals.is_open(&of));
}
