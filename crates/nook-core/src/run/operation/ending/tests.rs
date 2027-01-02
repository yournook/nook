use std::time::{Duration, Instant};

use jiff::Zoned;

use super::{Ending, text};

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
        let ending = Ending::new(now, secs(limit), false);
        let too_early = ending.tells(now + from.saturating_sub(Duration::from_millis(1)), true);
        assert_eq!(too_early, None, "{limit}");
        assert!(ending.tells(now + from, true).is_some(), "{limit}");
    }
}

#[test]
fn an_agent_hears_it_until_it_is_told() {
    let now = Instant::now();
    let mut ending = Ending::new(now, secs(3600), false);
    for _ in 0..2 {
        assert!(ending.tells(now + secs(3300), true).is_some());
    }
    ending.is_told = true;
    for later in [3300, 3599, 3600, 4000] {
        assert_eq!(ending.tells(now + secs(later), true), None);
    }
}

#[test]
fn an_agent_that_could_not_be_told_hears_it_half_a_minute_later() {
    let now = Instant::now();
    let mut ending = Ending::new(now, secs(3600), false);
    ending.put_off(now + secs(3300));
    assert_eq!(ending.tells(now + secs(3329), true), None);
    assert!(ending.tells(now + secs(3330), true).is_some());
}

#[test]
fn an_agent_hears_how_to_say_that_everything_is_done_and_that_what_is_missing_is_no_note() {
    let told = text(
        &"2027-01-02T14:05:09+02:00[+02:00]".parse().unwrap(),
        None,
        false,
    );
    for form in [
        "say there what is missing. That needs no note.",
        "a line that has only <nook-done/>",
    ] {
        assert!(told.contains(form), "{form}: {told}");
    }
}

/// Whether it solved the conflict shows without its words.
#[test]
fn an_agent_that_only_solves_a_conflict_does_not_hear_that_its_work_can_count_as_unfinished() {
    let now = Instant::now();
    for only_solves in [false, true] {
        let ending = Ending::new(now, secs(3600), only_solves);
        let told = ending.tells(now + secs(3300), true).unwrap();
        let says_so = told.contains("nook takes the work as unfinished");
        assert_eq!(says_so, !only_solves, "{told}");
        assert!(told.ends_with(" Your work is checked after you end by yourself."));
    }
}

#[test]
fn an_agent_hears_when_its_run_ends_and_how_soon_only_if_it_reads_that_at_once() {
    let end: Zoned = "2027-01-02T14:05:09+02:00[+02:00]".parse().unwrap();
    for (left, says) in [
        (None, ""),
        (Some(600), ", in about 10 minutes"),
        (Some(599), ", in about 9 minutes"),
        (Some(120), ", in about 2 minutes"),
        (Some(119), ", in about 1 minute"),
        (Some(59), ", in less than a minute"),
        (Some(0), ", in less than a minute"),
    ] {
        let told = text(&end, left.map(secs), false);
        let says = format!("stops this run at 14:05:09 (UTC+02:00){says}, when");
        assert!(told.contains(&says), "{left:?}: {told}");
    }
}

#[test]
fn the_time_that_an_agent_hears_is_that_of_the_end_of_its_limit() {
    for at_once in [true, false] {
        let (now, before) = (Instant::now(), Zoned::now());
        let ending = Ending::new(now, secs(3600), false);
        let told = ending.tells(now + secs(3300), at_once).unwrap();
        let after = Zoned::now();
        // It can be told in any second from before to after.
        let seconds = (0..).map(secs).map(|later| &before + later);
        let mut seconds = seconds.take_while(|at| *at <= &after + secs(1));
        let is_it = |at: Zoned| {
            let end = at + secs(300);
            told.contains(&end.strftime(" at %H:%M:%S (UTC%:z)").to_string())
        };
        assert!(seconds.any(is_it), "{told}");
        assert_eq!(told.contains("in about 5 minutes"), at_once, "{told}");
    }
}
