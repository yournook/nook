use nook_protocol::event::samples::{created, recorded};
use nook_protocol::event::{Event, HoldBy, MergeHeld, Origin};
use nook_protocol::pull_request::event::samples::sample_merge_started;
use nook_protocol::pull_request::merger::samples::{
    sample_hold, sample_run_to_merge, sample_status_to_merge,
};
use nook_protocol::pull_request::{PullRequestState, PullRequestStatus, numbers_of};
use nook_protocol::status::TaskReport;
use nook_protocol::task::Task;

use super::{held, lines, released, with_numbers, without_terminal};

fn report(auto_merge: bool, then: impl IntoIterator<Item = Event>) -> TaskReport {
    let mut events = sample_run_to_merge(created("nook/1"), auto_merge);
    events.extend(then);
    let events = recorded(events);
    { events.iter() }.fold(None, Task::after).unwrap().into()
}

fn by_person() -> Event {
    sample_hold(HoldBy::Person, None)
}

fn closed() -> Event {
    Event::PullRequestObserved(Box::new(PullRequestStatus {
        state: PullRequestState::Closed,
        ..sample_status_to_merge()
    }))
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
            "task 1 waits for you to merge it, and `nook task hold-merge 1 --release` can let \
             nook do it again",
        ),
        (
            report(true, [sent, by_person()]),
            "held task 1 back: you hold it back, but GitHub may still merge it",
        ),
        // A release changes nothing for these.
        (
            report(true, [closed(), by_person()]),
            "held task 1 back: nook does not merge it, because its pull request is closed",
        ),
        (
            report(false, [by_person()]),
            "held task 1 back, also if the settings ask nook to merge it later; they do not now",
        ),
    ] {
        assert_eq!(held(&now), expected);
    }
}

fn lead_and_gate() -> TaskReport {
    let origin = Origin::InGates {
        names: vec!["src/plan\u{1b}[2J.rs".to_owned(), "b.rs".to_owned()],
        more: 0,
        is_interrupted: true,
    };
    let held = [Origin::Lead, origin].map(|what| sample_hold(HoldBy::Nobody, Some(what)));
    report(true, held)
}

#[test]
fn a_release_without_numbers_names_everything_and_how_to_end_it() {
    let holds = &lead_and_gate().merge.holds;
    let [by_lead, by_gate] = numbers_of(holds)[..] else {
        panic!("{holds:?}");
    };
    assert_eq!(
        lines(holds),
        format!(
            "\n  {by_lead}: a lead started it or wrote something for it\n  {by_gate}: files changed \
             after a gate was interrupted (src/plan\\u{{1b}}[2J.rs, b.rs)"
        )
    );
    let how = without_terminal(report(true, []).id, holds);
    let command = format!("`nook task hold-merge 1 --release {by_lead},{by_gate}`");
    assert!(
        how.starts_with("changed nothing") && how.contains(&command),
        "{how}"
    );
}

#[test]
fn a_release_with_numbers_ends_exactly_these() {
    let now = lead_and_gate();
    let (id, holds) = (now.id, &now.merge.holds);
    let by_gate = holds[1].number;
    let one = with_numbers(id, holds, &[by_gate]).unwrap();
    assert_eq!(one, holds[1..]);
    assert_eq!(
        with_numbers(id, holds, &numbers_of(holds)).unwrap(),
        holds[..]
    );

    // The reason can have come again since, and nobody has read that.
    let gone = |holds| with_numbers(id, holds, &[by_gate, 99]).unwrap_err();
    assert_eq!(
        gone(holds).to_string(),
        format!(
            "changed nothing: number 99 does not hold task 1 back; it waits for you because{}",
            lines(holds)
        )
    );
    assert_eq!(
        gone(&[]).to_string(),
        format!(
            "changed nothing: number {by_gate} does not hold task 1 back; nothing holds it back now"
        )
    );
}

#[test]
fn a_release_says_who_merges_now() {
    assert_eq!(
        released(&report(true, []), &[]),
        "task 1: nook merges it by itself"
    );
    assert_eq!(
        released(&report(false, [nothing_holds()]), &[]),
        "task 1: the settings do not ask nook to merge it"
    );
}

#[test]
fn a_release_says_what_still_holds_and_whether_the_person_knew_it() {
    for auto_merge in [true, false] {
        let by_lead = sample_hold(HoldBy::Nobody, Some(Origin::Lead));
        let now = report(auto_merge, [nothing_holds(), by_lead, by_person()]);
        let holds = &now.merge.holds;
        let all = lines(holds);
        assert_eq!(
            released(&now, holds),
            format!("task 1 still waits for you because{all}")
        );
        assert_eq!(
            released(&now, &holds[..1]),
            format!("something new holds task 1 back by now, so it still waits for you{all}")
        );
    }
}
