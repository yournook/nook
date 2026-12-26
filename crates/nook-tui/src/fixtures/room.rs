//! Tasks and a gate that wait for space on the disk or for memory.

use nook_core::event::WaitsFor;
use nook_core::protocol::{NoRoom, Response};
use nook_core::task::{Task, TaskState};

use super::*;
use crate::app::App;
use crate::reader::Results;
use crate::theme::Scheme;

/// The disk with the worktrees is too full.
pub(crate) fn full_disk() -> NoRoom {
    NoRoom {
        reason: "the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB".to_owned(),
        short: "3.1 GB free on ~/.nook".to_owned(),
    }
}

/// Task 21 while its last gate waits for memory.
pub(crate) fn last_gate_waits_for_memory() -> (Task, Results) {
    let (mut overview, mut results) = last_gate_waits(None);
    for waiting in [
        &mut overview.waiting_check,
        &mut results.details.task.waiting_check,
    ] {
        waiting.as_mut().unwrap().waits_for = WaitsFor::Memory { memory: true };
    }
    (overview, results)
}

/// Two queued tasks on a full disk, of which the second also waits for the files of a task that
/// runs. After that, a gate and a queued task while memory is short.
pub(crate) fn room_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let queued = |id, reason| task(id, TaskState::Queued, reason, 40);
    let tasks = vec![
        task(1, TaskState::Running, "ready", 60),
        queued(2, "waiting for space on the disk"),
        same_files(3, 1),
    ];
    let mut disk = app(scheme, tasks);
    tell_room(&mut disk, Some(full_disk()));

    let (gate, results) = last_gate_waits_for_memory();
    let mut memory = app(scheme, vec![gate, queued(22, "waiting for memory")]);
    let short = NoRoom {
        reason: "memory is short, and wait_for_memory is true".to_owned(),
        short: "memory is short".to_owned(),
    };
    tell_room(&mut memory, Some(short));
    render(&mut memory, size.0, size.1);
    memory.settle_details();
    give_results(&mut memory, results);
    vec![("no-room-disk", disk), ("no-room-memory", memory)]
}

/// Tells the app what the machine lacks for the queued tasks.
fn tell_room(app: &mut App, no_room: Option<NoRoom>) {
    from_daemon(app, Update::Message(Response::NoRoom { no_room }));
}

#[test]
fn a_task_and_a_gate_say_that_they_wait_for_space_or_memory() {
    crate::golden::golden_screens(&crate::golden::TWO, room_screens);
}

#[test]
fn a_narrow_board_still_says_what_is_short_until_there_is_room() {
    for width in [60, 80] {
        let [(_, mut disk), (_, mut memory)] =
            <[_; 2]>::try_from(room_screens(Scheme::Plain, (width, 24)))
                .unwrap_or_else(|_| panic!("there are two screens"));
        let screen = text(&render(&mut disk, width, 24));
        let says = "3.1 GB free on ~/.nook";
        assert_eq!(screen.matches(says).count(), 1, "{screen}");
        let screen = text(&render(&mut memory, width, 24));
        assert!(screen.contains(" waits for memory"), "{screen}");
        assert!(screen.contains("memory is short"), "{screen}");

        tell_room(&mut disk, None);
        let screen = text(&render(&mut disk, width, 24));
        assert!(!screen.contains("GB free"), "{screen}");
    }
}
