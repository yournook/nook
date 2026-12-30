use std::time::Duration;

use nook_agent::{Limit, LimitKind, Report};

use super::*;
use crate::issue::Issue;
use crate::issue::counted::Counted;
use crate::issue::known::IssueRef;
use crate::lead::seen::{Issues, digest, news};
use crate::usage::{Answer, Finding};

fn counted(title: &str, body: &str, blocked_by: &[u64]) -> Counted {
    let blocked_by = blocked_by.iter().map(|number| IssueRef {
        repository: None,
        number: *number,
    });
    Counted {
        issue: Issue {
            number: 3,
            url: String::new(),
            title: title.to_owned(),
            body: body.to_owned(),
        },
        stranger: None,
        blocked_by: blocked_by.collect(),
    }
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[test]
fn an_issue_is_another_one_if_its_title_its_text_or_what_blocks_it_is() {
    let all = [
        counted("ab", "c", &[]),
        counted("a", "bc", &[]),
        counted("ab", "d", &[]),
        counted("ab", "c", &[1]),
        counted("ab", "c", &[1, 2]),
        counted("ab", "c", &[12]),
    ];
    for (place, one) in all.iter().enumerate() {
        assert_eq!(digest(one), digest(&one.clone()));
        for other in &all[place + 1..] {
            assert_ne!(digest(one), digest(other), "{one:?} {other:?}");
        }
    }
}

#[test]
fn news_are_the_issues_that_were_not_there_or_were_another() {
    let issues = |all: &[(u64, &str)]| -> Issues {
        let all = all
            .iter()
            .map(|(number, digest)| (*number, (*digest).to_owned()));
        all.collect()
    };
    let now = issues(&[(1, "a"), (2, "b"), (3, "c")]);
    for (before, expected) in [
        (None, vec![1, 2, 3]),
        (Some(issues(&[])), vec![1, 2, 3]),
        (Some(issues(&[(1, "a"), (2, "old"), (9, "z")])), vec![2, 3]),
        (Some(now.clone()), vec![]),
    ] {
        assert_eq!(news(before.as_ref(), &now), expected, "{before:?}");
    }
}

const HOUR: Duration = Duration::from_hours(1);

/// What Claude Code told right now of a limit.
fn told(is_near: bool, resets_at: Option<SystemTime>) -> Finding {
    Finding::Reported(Report {
        limits: vec![Limit {
            kind: LimitKind::Week,
            name: "week".to_owned(),
            percent: 85,
            resets_at,
            is_active: true,
            is_near,
        }],
        credits: None,
    })
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[test]
fn a_lead_waits_near_a_limit_of_its_own_plan_and_until_somebody_can_tell() {
    let now = SystemTime::now();
    let of = |kind: Kind, finding: Option<Finding>| Usage {
        answer: finding.map(|finding| Answer { at: now, finding }),
        ..Usage::unknown(kind)
    };
    let [claude_code, codex] = ["claude-code", "codex"].map(|kind| kind.parse().unwrap());
    let claude = |finding| of(claude_code, finding);
    let unavailable = Finding::Unavailable {
        reason: "It is not logged in.".to_owned(),
        earlier: None,
    };
    let near = || Some(told(true, None));
    let of_claude = Some(claude_code);
    for (what, usages, kind, waits) in [
        ("nobody is asked", vec![], None, false),
        ("not told yet", vec![claude(None)], of_claude, true),
        (
            "cannot tell",
            vec![claude(Some(unavailable))],
            of_claude,
            false,
        ),
        (
            "not near",
            vec![claude(Some(told(false, None)))],
            of_claude,
            false,
        ),
        ("near", vec![claude(near())], of_claude, true),
        ("near of another", vec![of(codex, near())], of_claude, false),
        ("nobody knows whose", vec![of(codex, near())], None, true),
        (
            "near until later",
            vec![claude(Some(told(true, Some(now + HOUR))))],
            of_claude,
            true,
        ),
        (
            "the window has ended",
            vec![claude(Some(told(true, Some(now - HOUR))))],
            of_claude,
            false,
        ),
        (
            "one of two",
            vec![claude(Some(told(false, None))), claude(near())],
            of_claude,
            true,
        ),
    ] {
        assert_eq!(waits_for_plan(&usages, kind, now), waits, "{what}");
    }
}

#[test]
fn the_marks_of_other_reasons_stay_and_a_file_that_nobody_understands_is_no_empty_one() {
    let home = nook_test_support::TempHome::new();
    let file = home.path().join("lead/woken.json");
    assert_eq!(read_marks(&file).unwrap(), Marks::new());
    for name in ["issues", "stopped"] {
        change_marks(&file, |marks| {
            marks.insert(name.to_owned(), Value::from(name));
        })
        .unwrap();
    }
    let names: Vec<_> = read_marks(&file).unwrap().into_keys().collect();
    assert_eq!(names, ["issues", "stopped"]);
    let directory = home.path().join("lead");
    let error = read_marks(&directory).unwrap_err().to_string();
    assert!(error.starts_with("could not read "), "{error}");
    fs::write(&file, "{").unwrap();
    let error = read_marks(&file).unwrap_err().to_string();
    assert!(error.contains("woken.json"), "{error}");
    change_marks(&file, Marks::clear).unwrap_err();
    assert_eq!(fs::read_to_string(&file).unwrap(), "{");
}

#[test]
fn the_starts_of_each_lead_are_counted_until_they_are_forgotten() {
    let wakes = Wakes::default();
    let [lead, other] = ["app", "api"].map(|name| LeadKey::Project(name.parse().unwrap()));
    assert_eq!(wakes.starts(&lead), 0);
    wakes.note_start(&other);
    wakes.note_start(&lead);
    wakes.note_start(&lead);
    assert_eq!((wakes.starts(&lead), wakes.starts(&other)), (2, 1));
    wakes.forget_starts(&lead);
    assert_eq!((wakes.starts(&lead), wakes.starts(&other)), (0, 1));
}

/// Whoever still looks for something that the person has turned off since says nothing of it anymore.
#[test]
fn what_began_before_the_person_changed_it_counts_no_more() {
    let wakes = Wakes::default();
    let [lead, other] = ["app", "api"].map(|name| LeadKey::Project(name.parse().unwrap()));
    let says = |what: &str| vec![what.to_owned()];
    let before = wakes.turn(&lead);
    for of in [&lead, &other] {
        wakes.set_troubles(of, before, Doing::Waking, says("no network"));
        wakes.note_start(of);
    }
    wakes.turned(&lead);
    assert_ne!(wakes.turn(&lead), before);
    assert_eq!(wakes.troubles(&lead), [""; 0]);
    assert_eq!(wakes.starts(&lead), 0);
    wakes.set_troubles(&lead, before, Doing::Waking, says("no network"));
    assert_eq!(wakes.troubles(&lead), [""; 0]);
    let now = wakes.turn(&lead);
    wakes.set_troubles(&lead, now, Doing::Waking, says("no login"));
    assert_eq!(wakes.troubles(&lead), ["no login"]);
    // Neither says anything about the other.
    wakes.set_troubles(&lead, now, Doing::Adding, says("no room"));
    assert_eq!(wakes.troubles(&lead), ["no room", "no login"]);
    wakes.set_troubles(&lead, now, Doing::Adding, Vec::new());
    assert_eq!(wakes.troubles(&lead), ["no login"]);
    // The other lead goes on.
    assert_eq!(wakes.turn(&other), before);
    assert_eq!(wakes.troubles(&other), ["no network"]);
    assert_eq!(wakes.starts(&other), 1);
}
