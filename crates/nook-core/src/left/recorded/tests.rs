use super::*;
use crate::event::{ProcessGroupStarted, ProcessesLeft};

fn started_in(boot: &str) -> Event {
    Event::ProcessGroupStarted(ProcessGroupStarted {
        pgid: 1,
        boot_id: boot.to_owned(),
        beside: None,
        leader_started: None,
        beside_started: None,
        mark: None,
        beside_mark: None,
    })
}

fn left(started: &[Option<&str>]) -> Event {
    let process = |started: Option<&str>| LeftProcess {
        pid: 4321,
        command: "server".to_owned(),
        started: started.map(str::to_owned),
    };
    Event::ProcessesLeft(ProcessesLeft {
        step: "agent".to_owned(),
        processes: started.iter().copied().map(process).collect(),
    })
}

#[test]
fn what_a_step_left_is_unknown_until_the_boot_of_that_step_is_over() {
    let (named, unnamed) = (Some("today"), None);
    let cases = [
        (vec![], false),
        (vec![started_in("now")], false),
        (vec![started_in("now"), left(&[named, named])], false),
        (vec![started_in("now"), left(&[])], true),
        (vec![started_in("now"), left(&[named, unnamed])], true),
        (vec![started_in("before"), left(&[])], false),
        // Nobody knows when it was.
        (vec![left(&[])], true),
        // What a later step says is only about that step.
        (
            vec![
                started_in("now"),
                left(&[]),
                started_in("now"),
                left(&[named]),
            ],
            true,
        ),
        (
            vec![
                started_in("before"),
                left(&[]),
                started_in("now"),
                left(&[named]),
            ],
            false,
        ),
        (
            vec![
                started_in("before"),
                left(&[named]),
                started_in("now"),
                left(&[]),
            ],
            true,
        ),
    ];
    for (events, is_unknown) in cases {
        let shown = format!("{events:?}");
        let found = RecordedLeft::in_events(events.into_iter());
        assert_eq!(found.is_unknown_in("now"), is_unknown, "{shown}");
    }
}
