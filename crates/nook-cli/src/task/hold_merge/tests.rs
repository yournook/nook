use nook_protocol::event::samples::{created, recorded};
use nook_protocol::event::{Event, HoldBy, MergeHeld, Origin};
use nook_protocol::pull_request::event::samples::sample_merge_started;
use nook_protocol::pull_request::merger::samples::{sample_hold, sample_run_to_merge};
use nook_protocol::pull_request::{FromOthers, MergeHold};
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

/// The agent ran without the setting, and a person released the task since.
fn nothing_holds() -> Event {
    Event::MergeHeld(MergeHeld {
        held: false,
        by: HoldBy::Nobody,
        what: None,
        ends: None,
    })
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
    let origin = Origin::InGates {
        names: vec!["src/plan\u{1b}[2J.rs".to_owned(), "b.rs".to_owned()],
        more: 0,
        is_interrupted: true,
    };
    let by_gate = MergeHold::By(FromOthers { number: 9, origin });
    assert_eq!(
        ends(id, &[MergeHold::ByPerson, by_gate]),
        "task 1 waited for you because\n  you hold it back\n  a gate was interrupted and left \
         files (src/plan\\u{1b}[2J.rs, b.rs)\n"
    );
    assert_eq!(ends(id, &[]), "nothing holds task 1 back\n");
    assert_eq!(
        released(&report(true, [])),
        "task 1: nook merges it by itself"
    );
    assert_eq!(
        released(&report(false, [nothing_holds()])),
        "task 1: the settings do not ask nook to merge it"
    );
}

#[test]
fn a_release_says_what_came_after_the_person_was_told() {
    let by_lead = || sample_hold(HoldBy::Nobody, Some(Origin::Lead));
    for auto_merge in [true, false] {
        let then = [nothing_holds(), by_lead(), by_person()];
        assert_eq!(
            released(&report(auto_merge, then)),
            "something new holds task 1 back by now, so it still waits for you\n  you hold it \
             back\n  a lead started it or wrote something for it"
        );
    }
}
