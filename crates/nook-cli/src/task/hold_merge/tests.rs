use nook_protocol::event::samples::{created, recorded};
use nook_protocol::event::{Event, HoldBy, Origin};
use nook_protocol::pull_request::MergeHold;
use nook_protocol::pull_request::event::samples::sample_merge_started;
use nook_protocol::pull_request::merger::samples::{sample_hold, sample_run_to_merge};
use nook_protocol::status::TaskReport;
use nook_protocol::task::Task;

use super::{ends, held, released};

fn report(auto_merge: bool, then: impl IntoIterator<Item = Event>) -> TaskReport {
    let mut events = sample_run_to_merge(created("nook/1"), auto_merge);
    events.extend(then);
    let events = recorded(events);
    { events.iter() }.fold(None, Task::after).unwrap().into()
}

fn by_person() -> Event {
    sample_hold(HoldBy::Person, None)
}

#[test]
fn a_hold_says_who_merges_now_and_whether_it_came_too_late() {
    let sent = Event::MergeStarted(sample_merge_started());
    for (now, expected) in [
        (
            report(true, [by_person()]),
            "task 1 waits for you to merge it, and `nook task hold-merge 1 --release` lets nook \
             do it again",
        ),
        (
            report(true, [sent, by_person()]),
            "held task 1 back: you hold it back, but GitHub may still merge it",
        ),
        (
            report(false, [by_person()]),
            "held task 1 back, also if the settings ask nook to merge it later; they do not now",
        ),
    ] {
        assert_eq!(held(&now), expected);
    }
}

#[test]
fn a_release_names_everything_that_it_ends() {
    let id = report(true, []).id;
    let files = Origin::InGates {
        names: vec!["src/plan\u{1b}[2J.rs".to_owned(), "b.rs".to_owned()],
        more: 0,
        is_interrupted: true,
    };
    assert_eq!(
        ends(id, &[MergeHold::ByPerson, MergeHold::By(files)]),
        "task 1 waited for you because\n  you hold it back\n  a gate was interrupted and left \
         files (src/plan\\u{1b}[2J.rs, b.rs)\n"
    );
    assert_eq!(ends(id, &[]), "nothing holds task 1 back\n");
    assert_eq!(
        released(&report(true, [])),
        "task 1: nook merges it by itself"
    );
    assert_eq!(
        released(&report(false, [])),
        "task 1: the settings do not ask nook to merge it"
    );
}
