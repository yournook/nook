use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::{CHANGED, NO_PLAN, QUERY, reached_limit, read};
use crate::{Limit, LimitKind, Report, Step};

/// What `codex app-server` prints before the answer: that to the first request, and news.
const BEFORE: &str = "{\"id\":1,\"result\":{\"userAgent\":\"codex\"}}\n\
                      {\"method\":\"account/updated\",\"params\":{\"authMode\":\"chatgpt\"}}\n";

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

fn answered(answer: &Value) -> Result<Report, String> {
    read(format!("{BEFORE}{answer}\n").as_bytes())
}

fn with_limits(limits: &Value) -> Result<Report, String> {
    answered(&json!({ "id": 2, "result": { "rateLimits": limits } }))
}

fn window(percent: &Value, minutes: &Value, resets_at: &Value) -> Value {
    json!({ "usedPercent": percent, "windowDurationMins": minutes, "resetsAt": resets_at })
}

/// The only limit of an answer with a window of this length.
fn one(minutes: &Value) -> (LimitKind, String) {
    let window = window(&json!(1), minutes, &json!(null));
    let limit = with_limits(&json!({ "primary": window })).unwrap().limits;
    (limit[0].kind, limit[0].name.clone())
}

#[test]
fn it_introduces_itself_then_asks_and_ends_with_the_answer() {
    let dialog = QUERY.dialog.unwrap();
    let next = |line: Value| (dialog.next)(line.to_string().as_bytes());
    let lines = |text: &str| -> Vec<Value> {
        assert!(text.ends_with('\n'), "{text}");
        let lines = text.lines().map(|line| serde_json::from_str(line).unwrap());
        lines.collect()
    };

    let hello = &lines(dialog.opening)[..];
    assert_eq!(hello.len(), 1);
    assert_eq!(hello[0]["method"], "initialize");
    assert_eq!(hello[0]["id"], 1);
    assert_eq!(hello[0]["params"]["clientInfo"]["name"], "nook");

    let Step::Say(question) = next(json!({ "id": 1, "result": {} })) else {
        panic!("it asks nothing");
    };
    let expected = [
        json!({ "method": "initialized" }),
        json!({ "id": 2, "method": "account/rateLimits/read" }),
    ];
    assert_eq!(lines(question), expected);

    for other in [
        json!({ "method": "account/rateLimits/updated", "params": {} }),
        json!({ "id": 1, "method": "a/question", "params": {} }),
        json!({ "id": 2, "method": "a/question", "params": {} }),
        json!("text"),
    ] {
        assert_eq!(next(other.clone()), Step::Wait, "{other}");
    }
    assert_eq!((dialog.next)(b"not JSON"), Step::Wait);
    for last in [
        json!({ "id": 2, "result": {} }),
        json!({ "id": 2, "error": { "code": -32600, "message": "no" } }),
        json!({ "id": 1, "error": { "code": -32600, "message": "no" } }),
    ] {
        assert_eq!(next(last.clone()), Step::End, "{last}");
    }
}

#[test]
fn an_answer_has_both_windows_and_the_one_that_is_used_most_is_marked() {
    let limits = |five_hours: f64, week: f64| {
        json!({
            "limitId": "codex",
            "limitName": null,
            "primary": window(&json!(five_hours), &json!(300), &json!(1_797_960_000)),
            "secondary": window(&json!(week), &json!(10_080), &json!(1_798_500_000)),
            "credits": { "hasCredits": false, "unlimited": false, "balance": null },
            "planType": "plus",
            "rateLimitReachedType": null,
        })
    };
    let limit = |kind, name: &str, percent, resets_at| Limit {
        kind,
        name: name.to_owned(),
        percent,
        resets_at: Some(at(resets_at)),
        is_active: false,
        is_near: false,
    };
    let session = limit(LimitKind::FiveHours, "5 hours", 43, 1_797_960_000);
    let week = limit(LimitKind::Week, "week", 80, 1_798_500_000);
    let expected = Report {
        limits: vec![
            session,
            Limit {
                is_active: true,
                is_near: true,
                ..week
            },
        ],
        credits: Some(false),
    };
    assert_eq!(with_limits(&limits(42.5, 80.0)), Ok(expected));

    for (shares, marked) in [((79.0, 12.0), [true, false]), ((12.0, 12.0), [true, false])] {
        let report = with_limits(&limits(shares.0, shares.1)).unwrap();
        let marks: Vec<_> = report.limits.iter().map(|it| it.is_active).collect();
        assert_eq!(marks, marked, "{shares:?}");
        assert!(!report.limits[0].is_near);
    }
}

#[test]
fn a_window_is_called_by_its_length_or_as_codex_calls_it() {
    for (minutes, kind, name) in [
        (json!(300), LimitKind::FiveHours, "5 hours"),
        (json!(10_080), LimitKind::Week, "week"),
        (json!(43_200), LimitKind::Other, "30 days"),
        (json!(1440), LimitKind::Other, "day"),
        (json!(120), LimitKind::Other, "2 hours"),
        (json!(60), LimitKind::Other, "hour"),
        (json!(299), LimitKind::Other, "299 minutes"),
        (json!(null), LimitKind::Other, "primary"),
    ] {
        assert_eq!(one(&minutes), (kind, name.to_owned()), "{minutes}");
    }
    let second = json!({ "secondary": { "usedPercent": 3 } });
    assert_eq!(with_limits(&second).unwrap().limits[0].name, "secondary");
}

#[test]
fn limits_of_only_one_model_are_told_from_those_of_the_plan() {
    let of = |id: &str, name: Value| {
        let week = window(&json!(100), &json!(10_080), &json!(null));
        let limits = json!({ "limitId": id, "limitName": name, "primary": week });
        let limit = with_limits(&limits).unwrap().limits.remove(0);
        (limit.kind, limit.name)
    };
    let other = |name: &str| (LimitKind::Other, name.to_owned());
    assert_eq!(of("codex_x", json!("X \u{1b}[31m1\n")), other("week (X 1)"));
    assert_eq!(of("codex_x", json!(null)), other("week (codex_x)"));
    assert_eq!(of("codex", json!("All")), (LimitKind::Week, "week".into()));
}

#[test]
fn credits_pay_if_there_are_some_and_no_limit_is_reached() {
    let credits = |has: bool, unlimited: bool, reached: Value| {
        let limits = json!({
            "credits": { "hasCredits": has, "unlimited": unlimited },
            "rateLimitReachedType": reached,
        });
        with_limits(&limits).unwrap().credits
    };
    assert_eq!(credits(false, false, json!(null)), Some(false));
    assert_eq!(credits(true, false, json!(null)), Some(true));
    assert_eq!(credits(false, true, json!(null)), Some(true));
    assert_eq!(credits(true, true, json!("a_reason")), Some(false));
    let primary = json!({ "primary": { "usedPercent": 3 } });
    assert_eq!(with_limits(&primary).unwrap().credits, None);
}

#[test]
fn a_refusal_says_why_and_an_answer_without_limits_is_no_report() {
    let refused = json!({ "id": 2, "error": {
        "code": -32600, "message": "authentication\nrequired\u{7}",
    } });
    let why = "Codex reports no limits: authentication required";
    assert_eq!(answered(&refused), Err(why.to_owned()));
    let nothing = json!({ "primary": null, "secondary": null, "credits": null });
    assert_eq!(with_limits(&nothing), Err(NO_PLAN.to_owned()));
}

#[test]
fn a_changed_shape_is_never_read_as_a_number() {
    for (percent, minutes, resets_at) in [
        (json!(null), json!(300), json!(1)),
        (json!("5"), json!(300), json!(1)),
        (json!(-1), json!(300), json!(1)),
        (json!(5), json!("300"), json!(1)),
        (json!(5), json!(300), json!("soon")),
        (json!(5), json!(300), json!(i64::MAX)),
    ] {
        let window = window(&percent, &minutes, &resets_at);
        let limits = json!({ "primary": { "usedPercent": 1 }, "secondary": window });
        assert_eq!(with_limits(&limits), Err(CHANGED.to_owned()), "{limits}");
    }
    for answer in [
        json!({ "id": 2, "result": {} }),
        json!({ "id": 2, "result": { "rateLimits": null } }),
        json!({ "id": 2 }),
    ] {
        assert_eq!(answered(&answer), Err(CHANGED.to_owned()), "{answer}");
    }
    for output in ["", "5% used", BEFORE] {
        assert_eq!(read(output.as_bytes()), Err(CHANGED.to_owned()), "{output}");
    }
}

/// The line with which a turn ended with this error.
fn ended(error: &Value) -> String {
    let payload = json!({ "type": "task_complete", "error": error });
    json!({ "type": "event_msg", "payload": payload }).to_string()
}

fn at_the_limit() -> String {
    ended(&json!({ "message": "You’ve hit it.", "codex_error_info": "usage_limit_exceeded" }))
}

/// The numbers in a transcript, with these shares and ends of the 5 hours and the week.
fn counted(windows: [(f64, Value); 2]) -> String {
    let [primary, secondary] = windows;
    let window = |(percent, resets_at): (f64, Value), minutes: u32| json!({ "used_percent": percent, "window_minutes": minutes, "resets_at": resets_at });
    let limits = json!({
        "limit_id": "codex",
        "limit_name": null,
        "primary": window(primary, 300),
        "secondary": window(secondary, 10_080),
        "credits": { "has_credits": false, "unlimited": false, "balance": null },
        "rate_limit_reached_type": null,
    });
    let payload = json!({ "type": "token_count", "info": null, "rate_limits": limits });
    json!({ "type": "event_msg", "payload": payload }).to_string()
}

/// The limit at which a turn with these lines stopped, and its end in seconds, or 0 if nobody
/// knows that.
fn stopped(lines: &[&str]) -> Option<(LimitKind, u64)> {
    let limit = reached_limit(lines.join("\n").as_bytes())?;
    assert_eq!(limit.agent.name(), "codex");
    let ends_at = limit.ends_at.unwrap_or(UNIX_EPOCH);
    let ends_at = ends_at.duration_since(UNIX_EPOCH).unwrap();
    Some((limit.kind, ends_at.as_secs()))
}

#[test]
fn a_turn_that_ended_at_a_limit_names_the_one_that_is_used_up() {
    let limit = at_the_limit();
    for (windows, expected) in [
        (
            [(100.0, json!(500)), (12.0, json!(900))],
            Some((LimitKind::FiveHours, 500)),
        ),
        (
            [(99.0, json!(500)), (100.0, json!(900))],
            Some((LimitKind::Week, 900)),
        ),
        (
            [(100.0, json!(500)), (100.0, json!(900))],
            Some((LimitKind::Week, 900)),
        ),
        (
            [(100.0, json!(901)), (100.0, json!(900))],
            Some((LimitKind::FiveHours, 901)),
        ),
        ([(99.0, json!(500)), (99.0, json!(900))], None),
        // Nobody knows when one of them ends, so nobody knows when an agent can work.
        (
            [(100.0, json!(500)), (100.0, json!(null))],
            Some((LimitKind::Week, 0)),
        ),
        (
            [(100.0, json!(null)), (100.0, json!(900))],
            Some((LimitKind::FiveHours, 0)),
        ),
        (
            [(100.0, json!(500)), (99.0, json!(null))],
            Some((LimitKind::FiveHours, 500)),
        ),
    ] {
        let numbers = counted(windows);
        assert_eq!(stopped(&[&numbers, &limit]), expected, "{numbers}");
    }
}

#[test]
fn a_limit_is_the_reason_only_if_the_conversation_ends_with_it() {
    let numbers = counted([(100.0, json!(500)), (12.0, json!(900))]);
    let low = counted([(1.0, json!(500)), (12.0, json!(900))]);
    let limit = at_the_limit();
    let expected = Some((LimitKind::FiveHours, 500));
    let context = r#"{"type":"turn_context","payload":{}}"#;
    let item = r#"{"type":"response_item","payload":{"type":"message"}}"#;
    let said = r#"{"type":"event_msg","payload":{"type":"user_message"}}"#;
    let cut_off = "ant\"}";

    let all = [cut_off, item, &low, &numbers, context, &limit, context, ""];
    assert_eq!(stopped(&all), expected);
    assert_eq!(stopped(&[&numbers, &limit, &low]), expected);
    for after in [item, said] {
        assert_eq!(stopped(&[&numbers, &limit, after]), None, "{after}");
        assert_eq!(stopped(&[&numbers, after, &limit]), None, "{after}");
    }
    assert_eq!(stopped(&[&numbers, &limit, &limit]), None);
    assert_eq!(stopped(&[&numbers]), None);
    assert_eq!(stopped(&[&limit]), None);
    assert_eq!(stopped(&[]), None);
}

#[test]
fn what_does_not_prove_a_limit_is_none() {
    let numbers = counted([(100.0, json!(500)), (12.0, json!(900))]);
    for error in [
        json!(null),
        json!({ "message": "You’ve hit your usage limit." }),
        json!({ "message": "", "codex_error_info": "server_overloaded" }),
        json!({ "message": "", "codex_error_info": { "other": 1 } }),
    ] {
        let ended = ended(&error);
        assert_eq!(stopped(&[&numbers, &ended]), None, "{error}");
        // It ended in another way after the limit.
        assert_eq!(stopped(&[&numbers, &at_the_limit(), &ended]), None);
    }
    let other_event = at_the_limit().replace("task_complete", "a_new_event");
    assert_eq!(stopped(&[&numbers, &other_event]), None);
    let empty = r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":null}}"#;
    assert_eq!(stopped(&[&numbers, empty, &at_the_limit()]), None);
}
