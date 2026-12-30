use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::Turn;

fn at(millis: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_hours(1) + Duration::from_millis(millis)
}

#[test]
fn an_agent_works_until_it_is_quiet_for_two_seconds() {
    let mut turn = Turn::new(at(0));
    assert!(!turn.works(at(0)));

    turn.told(at(1_000));
    assert!(turn.works(at(2_999)));
    assert!(!turn.works(at(3_000)));

    assert!(turn.printed(at(2_999)));
    assert!(turn.works(at(4_998)));
    assert!(!turn.works(at(4_999)));
}

#[test]
fn what_is_drawn_within_half_a_second_of_a_key_is_no_work() {
    let mut turn = Turn::new(at(0));
    assert!(!turn.printed(at(499)), "it draws its screen at the start");
    assert!(!turn.works(at(499)));
    assert!(turn.printed(at(500)));
    assert!(turn.works(at(500)));

    turn.stirred(at(5_000));
    assert!(!turn.printed(at(5_499)));
    assert!(!turn.works(at(5_499)));
    assert!(turn.printed(at(5_500)));

    // While it works, all that it prints is work.
    turn.stirred(at(6_000));
    assert!(turn.printed(at(6_001)));

    // Also after a message, which stirs it too.
    turn.told(at(20_000));
    assert!(turn.printed(at(20_001)));
    let mut turn = Turn::new(at(0));
    turn.told(at(20_000));
    assert!(turn.works(at(20_000)));
}
