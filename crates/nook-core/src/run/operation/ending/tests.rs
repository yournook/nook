use std::time::{Duration, Instant};

use super::Ending;

const fn secs(secs: u64) -> Duration {
    Duration::from_secs(secs)
}

#[test]
fn an_agent_has_a_sixth_of_its_limit_to_end_but_neither_too_little_nor_too_much() {
    let now = Instant::now();
    for (limit, before) in [
        (3600, 600),
        (1800, 300),
        (360, 60),
        (240, 60),
        (120, 60),
        (60, 30),
        (10, 5),
        (5400, 900),
        (86_400, 900),
    ] {
        let from = secs(limit - before);
        let mut ending = Ending::new(now, secs(limit));
        let too_early = ending.tell(now + from.saturating_sub(Duration::from_millis(1)));
        assert_eq!(too_early, None, "{limit}");
        assert!(ending.tell(now + from).is_some(), "{limit}");
    }
}

#[test]
fn an_agent_hears_it_once() {
    let now = Instant::now();
    let mut ending = Ending::new(now, secs(3600));
    assert!(ending.tell(now + secs(3300)).is_some());
    for later in [3300, 3599, 3600, 4000] {
        assert_eq!(ending.tell(now + secs(later)), None);
    }
}

#[test]
fn an_agent_hears_how_many_whole_minutes_are_left() {
    let now = Instant::now();
    for (after, left) in [
        (3000, "in about 10 minutes, when"),
        (3001, "in about 9 minutes, when"),
        (3480, "in about 2 minutes, when"),
        (3481, "in about 1 minute, when"),
        (3541, "in less than a minute, when"),
        (3601, "in less than a minute, when"),
    ] {
        let told = Ending::new(now, secs(3600)).tell(now + secs(after));
        let told = told.unwrap();
        assert!(told.contains(left), "{after}: {told}");
    }
}
