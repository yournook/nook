//! Answers of GitHub in a row, all with checks of the name `test`, and what Nook shows after
//! each.
//!
//! A check is written as what tells it, its result, and more:
//!
//! - `7` is the job 7 of the workflow `CI` after a push. `x` is a check run of another app and
//!   `s` a commit status, which have no job.
//! - `✗` failed, `✓` passed, `▸` runs, `↻` runs again, `?` was asked to run again.
//! - `.pr` is the workflow after `pull_request`. `.?` says nothing about who reports it, as an
//!   older version stored it.
//! - `@2` is the address of its page.
//!
//! `c2` instead of an answer is the user asking with `c` for the job 2 again.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use super::CheckSource;
use crate::event::{Event, RecordedEvent};
use crate::pull_request::alike::tell_apart;
use crate::pull_request::event::samples::sample_status;
use crate::pull_request::rerun::{AskedBy, CheckAgain, ChecksRunAgain, Reruns};
use crate::pull_request::{PullRequestCheck, PullRequestCheckOutcome, PullRequestStatus};
use crate::task::TaskId;

const MARKS: [(char, PullRequestCheckOutcome); 5] = [
    ('✗', PullRequestCheckOutcome::Failed),
    ('✓', PullRequestCheckOutcome::Passed),
    ('▸', PullRequestCheckOutcome::Running),
    ('↻', PullRequestCheckOutcome::RunningAgain),
    ('?', PullRequestCheckOutcome::AskedAgain),
];

fn check(written: &str) -> PullRequestCheck {
    let (written, address) = match written.split_once('@') {
        Some((written, address)) => (written, Some(address.to_owned())),
        None => (written, None),
    };
    let marked = |char: char| MARKS.iter().any(|(mark, _)| *mark == char);
    let at = written.find(marked).expect("a result");
    let (who, rest) = written.split_at(at);
    let mut rest = rest.chars();
    let mark = rest.next().unwrap();
    let (_, outcome) = MARKS.into_iter().find(|(it, _)| *it == mark).unwrap();
    let of_the_workflow = |event: &str| CheckSource::CheckRun {
        app: Some("github-actions".to_owned()),
        workflow: Some("CI".to_owned()),
        event: Some(event.to_owned()),
    };
    let source = match (who, rest.as_str()) {
        (_, ".?") => None,
        ("s", "") => Some(CheckSource::CommitStatus),
        ("x", "") => Some(CheckSource::CheckRun {
            app: Some("other".to_owned()),
            workflow: None,
            event: None,
        }),
        (_, "") => Some(of_the_workflow("push")),
        (_, ".pr") => Some(of_the_workflow("pull_request")),
        (_, more) => panic!("{more}"),
    };
    PullRequestCheck {
        name: "test".to_owned(),
        alike: None,
        source,
        outcome,
        url: address,
        job: who.parse().ok(),
        // Nothing compares it, so it keeps the letter of one that has no job.
        log: Some(PathBuf::from(who)),
        job_end: None,
    }
}

fn answered(written: &str) -> PullRequestStatus {
    let mut checks: Vec<_> = written.split_whitespace().map(check).collect();
    tell_apart(&mut checks);
    PullRequestStatus {
        checks,
        ..sample_status()
    }
}

fn shown(status: &PullRequestStatus) -> String {
    let names: HashSet<&str> = status.checks.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(names.len(), status.checks.len(), "{:?}", status.checks);
    // Also one that is kept, and those beside it, say which of the `test` each is.
    let are_twins = status.checks.len() > 1;
    for check in &status.checks {
        assert_eq!(check.on_github(), "test");
        assert_eq!(check.alike.is_some(), are_twins, "{:?}", status.checks);
    }
    let shown = status.checks.iter().map(|check| {
        let (mark, _) = MARKS
            .into_iter()
            .find(|(_, it)| *it == check.outcome)
            .unwrap();
        format!("{}{mark}", check.log.as_ref().unwrap().display())
    });
    shown.collect::<Vec<_>>().join(" ")
}

fn at(second: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(second)
}

/// Takes in each answer as a round of the daemon does, and compares what is shown then.
#[track_caller]
fn follow(row: &str, steps: &[(&str, &str)]) {
    let mut status: Option<PullRequestStatus> = None;
    let mut events = Vec::new();
    for (number, (answer, expected)) in steps.iter().enumerate() {
        let now = if let Some(job) = answer.strip_prefix('c') {
            let mut now = status.take().unwrap();
            let asked = ChecksRunAgain {
                commit: now.commit.clone(),
                by: AskedBy::User,
                checks: vec![CheckAgain {
                    name: "test".to_owned(),
                    job: job.parse().unwrap(),
                    run: 1,
                    was_cut_off: false,
                }],
            };
            now.ask_again(&asked);
            events.push(RecordedEvent {
                seq: 1,
                task: TaskId::new(1).unwrap(),
                recorded_at: at(0),
                event: Event::ChecksRunAgain(asked),
            });
            now
        } else {
            let mut now = answered(answer);
            if let Some(before) = &status {
                now = now.after(before);
                if now.may_follow_reruns(before) {
                    let reruns = Reruns::on(&now.commit, &events);
                    now.follow_reruns(before, &reruns, at(1));
                }
            }
            now
        };
        assert_eq!(shown(&now), *expected, "{row}, step {number}: {answer}");
        status = Some(now);
    }
}

#[test]
fn a_check_that_never_failed_is_not_reported_as_failed() {
    let steady = ("x✗ s▸", "x✗ s▸");
    follow("another app and a status", &[steady, steady]);
    let steady = ("x▸ s✗", "x▸ s✗");
    follow("the other way around", &[steady, steady]);
    follow(
        "stored by an older version",
        &[("x✗.? s▸.?", "x✗ s▸"), ("x✗ s▸", "x✗ s▸")],
    );
    follow(
        "two statuses without an address, listed in another order",
        &[("s✗ s▸", "s✗ s▸"), ("s▸ s✗", "s▸ s✗")],
    );
    follow(
        "one of another app that starts anew",
        &[("x✓ s✗", "x✓ s✗"), ("x▸ s✗", "x▸ s✗")],
    );
    follow(
        "replaced after it passed",
        &[("2✓", "2✓"), ("2✓ 7▸", "2✓ 7▸"), ("7▸", "7▸")],
    );
}

#[test]
fn a_check_that_runs_again_stays_so() {
    let beside = [("2✗", "2✗"), ("2✗ 7▸", "2✗ 7▸"), ("7▸", "7▸ 2↻")];
    let ends = |last| [&beside[..], &[("7▸", "7▸ 2↻"), (last, last)]].concat();
    follow("listed beside the failed one, then passes", &ends("7✓"));
    follow("listed beside the failed one, then fails", &ends("7✗"));
    follow(
        "the failed one is listed again",
        &[&beside[..], &[("2✗ 7▸", "2✗ 7▸")]].concat(),
    );
    follow(
        "a commit status gets a new address",
        &[("s✗@1", "s✗"), ("s▸@2", "s↻"), ("s▸@3", "s↻")],
    );
    follow(
        "the check of another app gets a new address",
        &[("x✗@1", "x✗"), ("x▸@2", "x↻")],
    );
}

#[test]
fn checks_without_a_job_are_told_apart_by_kind_address_and_result() {
    follow(
        "of two at one address, the one that runs again stays that one",
        &[("s✗ s✓", "s✗ s✓"), ("s▸ s✓", "s↻ s✓"), ("s▸ s▸", "s↻ s▸")],
    );
    follow(
        "the one that runs stays it, and the failed one runs beside it",
        &[("s✗ s▸", "s✗ s▸"), ("s▸ s▸", "s▸ s↻")],
    );
    follow(
        "the one that passed stays it",
        &[("s✗ s✓", "s✗ s✓"), ("s✓ s▸", "s✓ s↻")],
    );
    follow("one is added", &[("s✗", "s✗"), ("s✗ s▸", "s✗ s▸")]);
    follow(
        "two take the place of one",
        &[("s✗", "s✗"), ("s▸ s▸", "s▸ s▸ s↻")],
    );
    follow(
        "the address tells which it is",
        &[("s✓@1 s✗@2", "s✓ s✗"), ("s▸@2 x▸", "s↻ x▸")],
    );
    follow(
        "one at another address is not one of those at this one",
        &[("s✓@1 s✗@1 s✓@2", "s✓ s✗ s✓"), ("s✓@1 s▸@1", "s✓ s↻")],
    );
    follow(
        "a commit status is not the check of another app",
        &[("x✗", "x✗"), ("s▸", "s▸")],
    );
    follow(
        "a job is not one without a job, also if nothing tells who reports them",
        &[
            ("2✓.? x✗.?", "2✓ x✗"),
            ("2✓.? x▸.?", "2✓ x↻"),
            ("7▸.?", "7▸ x↻"),
        ],
    );
    follow(
        "nor the other way around",
        &[
            ("2✗.? x✓.?", "2✗ x✓"),
            ("7▸.? x✓.?", "7↻ x✓"),
            ("x▸.?", "x▸ 7↻"),
        ],
    );
}

#[test]
fn checks_of_one_name_that_are_replaced_at_once() {
    follow(
        "nothing tells which is which",
        &[
            ("2✗ 3✓", "2✗ 3✓"),
            ("7▸ 8▸", "7▸ 8▸ 2↻"),
            ("7✓ 8▸", "7✓ 8▸ 2↻"),
            ("7✓ 8✓", "7✓ 8✓"),
        ],
    );
    follow(
        "nor after one of the new ones ran again",
        &[
            ("2✗ 3✓", "2✗ 3✓"),
            ("7▸ 8▸", "7▸ 8▸ 2↻"),
            ("7▸ 9▸", "7▸ 9▸ 2↻"),
        ],
    );
    follow(
        "what started them tells",
        &[("2✗ 3✓.pr", "2✗ 3✓"), ("7▸ 8▸.pr", "7↻ 8▸")],
    );
    follow(
        "but not if an older version stored the first",
        &[("2✗.? 3✓.?", "2✗ 3✓"), ("7▸ 8▸.pr", "7▸ 8▸ 2↻")],
    );
    follow("both had failed", &[("2✗ 3✗", "2✗ 3✗"), ("7▸ 8▸", "7↻ 8↻")]);
    follow(
        "both had failed, and GitHub lists them one after the other",
        &[
            ("2✗ 3✗", "2✗ 3✗"),
            ("7▸", "7↻ 3↻"),
            ("7▸ 8▸", "7↻ 8↻"),
            ("7✓ 8✓", "7✓ 8✓"),
        ],
    );
    follow(
        "there are more than there were",
        &[("2✗", "2✗"), ("7▸ 8▸", "7▸ 8▸ 2↻"), ("7✓ 8✓", "7✓ 8✓")],
    );
}

#[test]
fn checks_that_disappear_and_checks_that_are_added() {
    follow("disappears for good", &[("2✗", "2✗"), ("", ""), ("", "")]);
    follow(
        "beside one that passed",
        &[("2✗ 3✓", "2✗ 3✓"), ("3✓", "3✓")],
    );
    follow(
        "beside one that another event started",
        &[("2✗ 3▸.pr", "2✗ 3▸"), ("3▸.pr", "3▸")],
    );
    follow(
        "one is added",
        &[("2✗", "2✗"), ("2✗ 9▸", "2✗ 9▸"), ("2✗ 9✓", "2✗ 9✓")],
    );
    follow(
        "from one to two and back, while the second fails",
        &[("2▸", "2▸"), ("2▸ 7✗", "2▸ 7✗"), ("7✗", "7✗")],
    );
}

#[test]
fn three_checks_of_one_name() {
    let steady = ("1✗ 2✓ 3▸", "1✗ 2✓ 3▸");
    follow(
        "the failed one is replaced",
        &[
            steady,
            steady,
            ("4▸ 2✓ 3▸", "4↻ 2✓ 3▸"),
            ("4✓ 2✓ 3✓", "4✓ 2✓ 3✓"),
        ],
    );
    follow(
        "all three are replaced",
        &[
            ("1✗ 2✓ 3✗", "1✗ 2✓ 3✗"),
            ("4▸ 5▸ 6▸", "4▸ 5▸ 6▸ 1↻ 3↻"),
            ("4✓ 5✓ 6✓", "4✓ 5✓ 6✓"),
        ],
    );
}

#[test]
fn a_rerun_that_was_asked_for_one_of_two() {
    follow(
        "started by different events",
        &[
            ("2✗ 5✗.pr", "2✗ 5✗"),
            ("c2", "2? 5✗"),
            ("2✗ 5✗.pr", "2? 5✗"),
            ("5✗.pr", "5✗ 2?"),
            ("7▸ 5✗.pr", "7▸ 5✗"),
            ("7✓ 5✗.pr", "7✓ 5✗"),
        ],
    );
    follow(
        "of one kind",
        &[
            ("2✗ 5✗", "2✗ 5✗"),
            ("c2", "2? 5✗"),
            ("5✗", "5✗ 2?"),
            ("7▸ 5✗", "7▸ 5✗"),
            ("7✗ 5✗", "7✗ 5✗"),
        ],
    );
    follow(
        "with one that passed, which gets another job too",
        &[("2✗ 5✓", "2✗ 5✓"), ("c2", "2? 5✓"), ("7▸ 8✓", "7▸ 8✓")],
    );
    follow(
        "the other one is not listed for a moment",
        &[("2✗ 5✗", "2✗ 5✗"), ("c2", "2? 5✗"), ("7▸", "7▸ 5↻")],
    );
}
