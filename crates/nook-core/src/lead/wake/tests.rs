use std::time::Duration;

use nook_agent::{Limit, LimitKind, Report};

use super::*;
use crate::issue::Issue;
use crate::issue::known::IssueRef;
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
    fs::write(&file, "{").unwrap();
    let error = read_marks(&file).unwrap_err().to_string();
    assert!(error.contains("woken.json"), "{error}");
    change_marks(&file, Marks::clear).unwrap_err();
    assert_eq!(fs::read_to_string(&file).unwrap(), "{");
}

#[test]
fn starts_are_counted_for_the_same_marks_only() {
    let wakes = Wakes::default();
    let lead = LeadKey::Project("app".parse().unwrap());
    let marks = |text: &str| Marks::from([("issues".to_owned(), Value::from(text))]);
    assert_eq!(wakes.starts(&lead, &marks("a")), 0);
    wakes.note_start(&lead, &marks("a"));
    wakes.note_start(&lead, &marks("a"));
    assert_eq!(wakes.starts(&lead, &marks("a")), 2);
    assert_eq!(wakes.starts(&lead, &marks("b")), 0);
    wakes.note_start(&lead, &marks("b"));
    assert_eq!(wakes.starts(&lead, &marks("b")), 1);
    wakes.forget_starts(&lead);
    assert_eq!(wakes.starts(&lead, &marks("b")), 0);
}

/// Whoever still looks for something that the person has turned off since says nothing of it anymore.
#[test]
fn what_began_before_the_person_changed_it_counts_no_more() {
    let wakes = Wakes::default();
    let [lead, other] = ["app", "api"].map(|name| LeadKey::Project(name.parse().unwrap()));
    let says = |what: &str| vec![what.to_owned()];
    let before = wakes.turn(&lead);
    for of in [&lead, &other] {
        wakes.set_troubles(of, before, says("no network"));
        wakes.note_start(of, &Marks::new());
    }
    wakes.turned(&lead);
    assert_ne!(wakes.turn(&lead), before);
    assert_eq!(wakes.troubles(&lead), [""; 0]);
    assert_eq!(wakes.starts(&lead, &Marks::new()), 0);
    wakes.set_troubles(&lead, before, says("no network"));
    assert_eq!(wakes.troubles(&lead), [""; 0]);
    wakes.set_troubles(&lead, wakes.turn(&lead), says("no login"));
    assert_eq!(wakes.troubles(&lead), ["no login"]);
    // The other lead goes on.
    assert_eq!(wakes.turn(&other), before);
    assert_eq!(wakes.troubles(&other), ["no network"]);
    assert_eq!(wakes.starts(&other, &Marks::new()), 1);
}

#[test]
fn a_lead_was_told_only_of_the_issues_that_it_has_listed_and_of_those_from_before() {
    let seen = |under, all: &[(&str, &[(u64, &str)])]| {
        let projects = all.iter().map(|(project, issues)| {
            let issues = issues.iter();
            let issues = issues.map(|(number, digest)| (*number, (*digest).to_owned()));
            (project.parse().unwrap(), issues.collect())
        });
        Seen {
            under,
            projects: projects.collect(),
        }
    };
    let (add, suggest) = (FromIssues::Add, FromIssues::Suggest);
    let app: &[(u64, &str)] = &[(1, "a"), (2, "new"), (3, "c")];
    let now = seen(add, &[("app", app), ("api", &[(1, "x")])]);
    let before: &[(&str, &[(u64, &str)])] = &[("app", &[(1, "a"), (2, "old"), (9, "gone")])];
    let listed = |all: &[(&str, &[u64])]| -> Listed {
        let all = all.iter();
        all.map(|(project, issues)| {
            let issues = issues.iter().copied();
            (project.parse().unwrap(), issues.collect())
        })
        .collect()
    };
    let nothing: &[(u64, &str)] = &[];
    for (under, lists, expected) in [
        // It could not read them.
        (add, listed(&[]), [&[(1, "a"), (2, "old")][..], nothing]),
        (add, listed(&[("app", &[1, 2, 3])]), [app, nothing]),
        // It has read only a part of them.
        (
            add,
            listed(&[("app", &[3]), ("api", &[1])]),
            [&[(1, "a"), (2, "old"), (3, "c")], &[(1, "x")]],
        ),
        (
            add,
            listed(&[("app", &[3]), ("app", &[2])]),
            [&[(1, "a"), (2, "new"), (3, "c")], nothing],
        ),
        // It was to do something else with them.
        (suggest, listed(&[("app", &[2])]), [&[(2, "new")], nothing]),
    ] {
        let told = now.clone().once_listed(&seen(under, before), &lists);
        let expected = seen(add, &[("app", expected[0]), ("api", expected[1])]);
        assert_eq!(told, expected, "{under:?} {lists:?}");
    }
}
