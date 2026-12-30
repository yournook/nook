use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::Waiting;

fn at(millis: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_hours(1) + Duration::from_millis(millis)
}

/// Lets the agent print ten times a second, from `from` to `to`.
fn moves(waiting: &mut Waiting, from: u64, to: u64) {
    for now in (from..=to).step_by(100) {
        waiting.printed(at(now));
    }
}

#[test]
fn an_agent_that_moved_its_screen_waits_after_ten_quiet_seconds() {
    let mut waiting = Waiting::new(at(0), true);
    moves(&mut waiting, 1_000, 3_000);
    assert!(!waiting.waits(at(3_000)));
    assert!(!waiting.waits(at(12_999)));
    assert!(waiting.waits(at(13_000)));

    // The user looks at it and begins to type.
    waiting.stirred(at(20_000));
    waiting.printed(at(20_010));
    assert!(waiting.waits(at(20_010)));

    waiting.told(at(21_000), true);
    assert!(!waiting.waits(at(21_000)));
    assert!(!waiting.waits(at(30_999)));
    assert!(waiting.waits(at(31_000)));
}

#[test]
fn an_agent_that_waits_goes_on_once_its_screen_moves_for_two_seconds() {
    let mut waiting = Waiting::new(at(0), true);
    moves(&mut waiting, 1_000, 3_000);

    // It draws something once in a while.
    for now in [20_000, 22_000, 24_000] {
        waiting.printed(at(now));
        assert!(waiting.waits(at(now)), "{now}");
    }

    moves(&mut waiting, 30_000, 31_900);
    assert!(waiting.waits(at(31_900)));
    waiting.printed(at(32_000));
    assert!(!waiting.waits(at(32_000)));
    assert!(!waiting.waits(at(41_999)));
    assert!(waiting.waits(at(42_000)));
}

#[test]
fn nothing_is_said_of_an_agent_that_works_without_a_sign() {
    let mut waiting = Waiting::new(at(0), true);
    moves(&mut waiting, 1_000, 2_900);
    assert!(!waiting.waits(at(60_000)));

    // What moved before a message does not count for what moves after it.
    moves(&mut waiting, 61_000, 62_000);
    waiting.told(at(62_050), true);
    moves(&mut waiting, 62_100, 64_000);
    assert!(!waiting.waits(at(120_000)));

    moves(&mut waiting, 130_000, 132_000);
    assert!(waiting.waits(at(142_000)));
}

#[test]
fn an_agent_without_work_waits_until_it_gets_some() {
    let mut waiting = Waiting::new(at(0), false);
    assert!(!waiting.waits(at(9_999)));
    assert!(waiting.waits(at(10_000)));

    waiting.told(at(11_000), false);
    assert!(!waiting.waits(at(20_999)));
    assert!(waiting.waits(at(21_000)), "it only got an answer");

    waiting.told(at(22_000), true);
    assert!(!waiting.waits(at(60_000)));
}
