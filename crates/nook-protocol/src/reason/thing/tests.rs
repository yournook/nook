use std::path::PathBuf;

use super::*;
use crate::cause::CauseKind;
use crate::event::SignalKind;
use crate::protocol::Response;
use crate::protocol::samples::status::all;

fn details(signals: Vec<Signal>) -> TaskDetails {
    let mut samples = all().responses.into_iter();
    let details = samples.find_map(|response| match response {
        Response::TaskDetails(details) => Some(*details),
        _ => None,
    });
    TaskDetails {
        signals,
        ..details.expect("there is a sample")
    }
}

fn signal(kind: SignalKind, subject: Subject) -> Signal {
    Signal {
        kind,
        subject: Some(subject),
        detail: String::new(),
    }
}

fn file(path: &str, line: Option<u32>) -> Subject {
    Subject::File {
        path: path.to_owned(),
        line,
    }
}

fn gate(name: &str) -> Subject {
    Subject::Check {
        name: name.to_owned(),
    }
}

fn cause(kind: CauseKind, look_at: Vec<Place>) -> Cause {
    Cause {
        kind,
        text: String::new(),
        detail: None,
        over_at: None,
        look_at,
    }
}

fn place(path: &str) -> Place {
    Place::File {
        path: path.to_owned(),
        line: None,
    }
}

fn page() -> Place {
    Place::Page {
        url: "https://github.com/yournook/app/pull/40".to_owned(),
    }
}

/// The places of the signals in each thing.
fn grouped(signals: &[Signal]) -> Vec<Vec<usize>> {
    let place = |signal: &&Signal| signals.iter().position(|it| it == *signal).unwrap();
    let things = things_to_approve(signals).into_iter();
    things
        .map(|whys| whys.iter().map(place).collect())
        .collect()
}

/// Protects `docs/task-model.md#what-there-is-to-look-at`.
#[test]
fn the_reasons_about_one_file_are_one_thing_whatever_their_lines() {
    let signals = [
        signal(SignalKind::ProtectedFileChanged, file("auth.md", None)),
        signal(SignalKind::TestWeakened, file("a_test.rs", Some(4))),
        signal(SignalKind::TestWeakened, file("a_test.rs", Some(9))),
        signal(SignalKind::HighRisk, file("auth.md", None)),
        signal(SignalKind::HighRisk, file("docs/auth.md", None)),
    ];
    assert_eq!(grouped(&signals), [vec![0, 3], vec![1, 2], vec![4]]);
}

#[test]
fn the_reasons_about_one_gate_are_one_thing_and_a_file_with_its_name_is_another() {
    let signals = [
        signal(SignalKind::GateNotPassed, gate("lint")),
        signal(SignalKind::HighRisk, file("lint", None)),
        signal(SignalKind::ResultChanged, gate("lint")),
        signal(SignalKind::NoTestRan, gate("test")),
    ];
    assert_eq!(grouped(&signals), [vec![0, 2], vec![1], vec![3]]);
}

/// Two of them can look the same and be about something else.
#[test]
fn what_is_about_no_file_and_no_gate_stays_alone() {
    let whole = |kind| Signal {
        kind,
        subject: None,
        detail: String::new(),
    };
    let signals = [
        whole(SignalKind::NothingChanged),
        whole(SignalKind::NoGate),
        signal(SignalKind::AgentUnheard, Subject::Agent { run: 1 }),
        signal(SignalKind::NoteLeft, Subject::Note { run: 1 }),
    ];
    assert_eq!(grouped(&signals).len(), signals.len());
}

/// What each thing is about, by the kinds of its causes.
fn of_causes(details: &TaskDetails, causes: Vec<Cause>) -> Vec<Vec<CauseKind>> {
    let needs_you = NeedsYou {
        causes,
        actions: Vec::new(),
    };
    let things = things(details, &needs_you).into_iter();
    let kinds = things.map(|whys| {
        let kinds = whys.iter().map(|why| match why {
            Why::Cause(cause, _) => cause.kind,
            Why::Signal(_) => CauseKind::Review,
        });
        kinds.collect()
    });
    kinds.collect()
}

#[test]
fn several_files_are_only_the_same_as_exactly_these_files() {
    let (two, one) = (vec![place("a"), place("b"), page()], vec![place("a")]);
    let causes = vec![
        cause(CauseKind::YouMerge, two.clone()),
        cause(CauseKind::CiFailed, one),
        cause(CauseKind::UpdateFailed, vec![place("b"), place("a")]),
        cause(CauseKind::PushFailed, vec![page()]),
        cause(CauseKind::PullRequestClosed, vec![page()]),
    ];
    let expected = [
        vec![CauseKind::YouMerge, CauseKind::UpdateFailed],
        vec![CauseKind::CiFailed],
        vec![CauseKind::PushFailed],
        vec![CauseKind::PullRequestClosed],
    ];
    assert_eq!(of_causes(&details(Vec::new()), causes), expected);
}

#[test]
fn a_cause_with_the_log_of_one_gate_is_about_that_gate() {
    let lint = signal(SignalKind::GateNotPassed, gate("test"));
    let details = details(vec![lint]);
    let mut gates = details.logs.iter().filter(|log| log.is_gate());
    let log = gates.next().expect("a gate has a log");
    let stdout = log.stdout.clone();
    assert_eq!(log.name, "test");
    let log_at = |file: PathBuf| Place::Log {
        name: "test".to_owned(),
        run: Some(1),
        files: vec![file],
    };
    let review = || cause(CauseKind::Review, Vec::new());
    let failed = |look_at| cause(CauseKind::GateFailed, look_at);

    let one = vec![review(), failed(vec![log_at(stdout.clone())])];
    let together = [vec![CauseKind::Review, CauseKind::GateFailed]];
    assert_eq!(of_causes(&details, one), together);

    // Another log, and one of several things to look at.
    let elsewhere = log_at("/tmp/other".into());
    for look_at in [
        vec![elsewhere.clone()],
        vec![log_at(stdout.clone()), elsewhere],
        vec![log_at(stdout), place("a")],
    ] {
        let apart = [vec![CauseKind::Review], vec![CauseKind::GateFailed]];
        let all = vec![review(), failed(look_at)];
        assert_eq!(of_causes(&details, all), apart);
    }
}

#[test]
fn causes_of_one_kind_are_told_apart() {
    let details = details(Vec::new());
    let needs_you = NeedsYou {
        causes: vec![
            cause(CauseKind::CiFailed, Vec::new()),
            cause(CauseKind::PushFailed, Vec::new()),
            cause(CauseKind::CiFailed, Vec::new()),
        ],
        actions: Vec::new(),
    };
    let nth = things(&details, &needs_you)
        .into_iter()
        .map(|whys| match whys[..] {
            [Why::Cause(_, nth)] => nth,
            _ => panic!("{whys:?}"),
        });
    assert_eq!(nth.collect::<Vec<_>>(), [0, 0, 1]);
}
