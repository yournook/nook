//! The terminals that paired devices have opened.

use super::*;

async fn ends(shell: &Shell) {
    let over = timeout(DEADLINE, shell.until_over()).await;
    over.expect("it ends");
}

/// Protects `docs/security-model.md#the-terminal-of-a-person`.
#[tokio::test]
async fn a_device_that_is_removed_takes_only_its_own_terminals_with_it() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let scheduler = &terminals.app.scheduler;
    let (of_phone, of_person) = (terminals.of_task(), terminals.of_clone());
    terminals.open_from("phone", &of_phone).await;
    terminals.try_open(&of_person).await.unwrap();
    // To type in one that is there makes it nobody else's.
    assert!(terminals.open_from("phone", &of_person).await.was_open);
    let _program = terminals.runs_a_program(&of_phone).await;
    let shell = terminals.shell(&of_phone);

    assert!(!scheduler.close_terminals_of_devices(Some("tablet")));
    assert!(scheduler.close_terminals_of_devices(Some("phone")));

    assert!(shell.attach(SIZE).is_none());
    ends(&shell).await;
    let open = scheduler.open_terminals(&terminals.app.project);
    assert!(open.clone && open.tasks.is_empty());
}

/// Protects `docs/security-model.md#the-terminal-of-a-person`.
#[tokio::test]
async fn without_any_device_only_what_the_person_opened_on_the_computer_stays() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let scheduler = &terminals.app.scheduler;
    let (of_phone, of_person) = (terminals.of_task(), terminals.of_clone());
    terminals.open_from("phone", &of_phone).await;
    terminals.try_open(&of_person).await.unwrap();
    let shell = terminals.shell(&of_phone);

    assert!(scheduler.close_terminals_of_devices(None));
    ends(&shell).await;
    assert!(terminals.is_open(&of_person));
    assert!(!scheduler.close_terminals_of_devices(None));
}

/// Whoever removes a worktree holds the seat of its terminal, and that can take minutes.
#[tokio::test]
async fn none_waits_for_another_terminal_to_end_and_one_that_just_opens_does_so_too() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let scheduler = &terminals.app.scheduler;
    let (open, opens) = (terminals.of_task(), terminals.of_clone());
    terminals.open_from("phone", &open).await;
    let shell = terminals.shell(&open);
    let alone = scheduler.0.terminals.seat(&opens).alone().await;
    let mut opening = Box::pin(terminals.open_from("phone", &opens));
    let waits = timeout(Duration::ZERO, &mut opening).await;
    assert!(waits.is_err(), "somebody has the seat");

    assert!(scheduler.close_terminals_of_devices(Some("phone")));

    assert!(shell.is_ending());
    drop(alone);
    opening.await;
    let attached = scheduler.attach_terminal(opens.clone(), SIZE).await;
    assert!(attached.is_err(), "nobody can type in it");
    let seat = scheduler.0.terminals.seat(&opens);
    if let Some(shell) = seat.program() {
        ends(&shell).await;
    }

    // The device can be paired again.
    terminals.open_from("phone", &opens).await;
    assert!(!terminals.shell(&opens).is_ending());
}
