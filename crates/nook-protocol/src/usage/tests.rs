use std::time::{Duration, UNIX_EPOCH};

use nook_agent::Kind;
use serde_json::json;

use super::{Answer, Earlier, Finding, Report, Usage};

fn kind() -> Kind {
    Kind::of_template()
}

/// How long the fake answer takes.
const ANSWER: Duration = Duration::from_secs(5);

#[test]
fn a_kind_is_used_once_it_is_asked_unless_no_agent_is_of_it() {
    let usage = |asking, answer: Option<Finding>| Usage {
        asking,
        answer: answer.map(|finding| Answer {
            at: UNIX_EPOCH,
            finding,
        }),
        ..Usage::unknown(kind())
    };
    assert!(!usage(false, None).is_used());
    assert!(usage(true, None).is_used());
    for asking in [false, true] {
        assert!(!usage(asking, Some(Finding::NotUsed)).is_used());
        assert!(usage(asking, Some(failed("busy"))).is_used());
    }
}

fn report(credits: bool) -> Report {
    Report {
        limits: Vec::new(),
        credits: Some(credits),
    }
}

fn failed(reason: &str) -> Finding {
    Finding::Unavailable {
        reason: reason.to_owned(),
        earlier: None,
    }
}

#[test]
fn numbers_are_true_for_half_an_hour_also_after_a_failure() {
    const MINUTE: Duration = Duration::from_mins(1);
    let told = UNIX_EPOCH + Duration::from_hours(500_000);
    let answer = |at, finding| Usage {
        answer: Some(Answer { at, finding }),
        ..Usage::unknown(kind())
    };
    let expected = report(true);
    let failure = Finding::Unavailable {
        reason: "busy".to_owned(),
        earlier: Some(Earlier {
            at: told,
            report: report(true),
        }),
    };
    for usage in [
        answer(told, Finding::Reported(report(true))),
        answer(told + MINUTE * 29, failure),
    ] {
        let numbers = Some((told, &expected));
        assert_eq!(usage.numbers(told + MINUTE * 30 - ANSWER), numbers);
        assert_eq!(usage.numbers(told + MINUTE * 30), None);
        assert_eq!(usage.numbers(told - MINUTE), numbers, "the clock went back");
    }
}

#[test]
fn a_failure_is_written_as_before_unless_there_are_earlier_numbers() {
    let usage = |earlier| Usage {
        answer: Some(Answer {
            at: UNIX_EPOCH + Duration::from_secs(9),
            finding: Finding::Unavailable {
                reason: "busy".to_owned(),
                earlier,
            },
        }),
        ..Usage::unknown(kind())
    };
    let without = json!({
        "kind": kind().name(),
        "asking": false,
        "answer": { "at_ms": 9000, "finding": "unavailable", "reason": "busy" },
    });
    let mut with = without.clone();
    with["answer"]["earlier"] = json!({
        "at_ms": 5000,
        "report": { "limits": [], "credits": true },
    });
    let earlier = Earlier {
        at: UNIX_EPOCH + Duration::from_secs(5),
        report: report(true),
    };
    for (usage, json) in [(usage(None), without), (usage(Some(earlier)), with)] {
        assert_eq!(serde_json::to_value(&usage).unwrap(), json);
        assert_eq!(serde_json::from_value::<Usage>(json).unwrap(), usage);
    }
}
