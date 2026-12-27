use std::time::{Duration, UNIX_EPOCH};

use serde_json::{Value, json};

use super::{CHANGED, ClaudeCode, NO_PLAN, NOT_FOUND_OUT, read};
use crate::{Adapter as _, Limit, LimitKind, Report, Sandbox};

/// What Claude Code 2.1.353 answered, without what is not about the limits.
const RECORDED: &str = include_str!("../../../nook-core/tests/fixtures/claude-usage.jsonl");

fn limit(kind: LimitKind, name: &str, percent: u32, resets_at: u64, is_active: bool) -> Limit {
    Limit {
        kind,
        name: name.to_owned(),
        percent,
        resets_at: Some(UNIX_EPOCH + Duration::from_secs(resets_at)),
        is_active,
        is_near: false,
    }
}

/// Reads an answer with these `rate_limits`.
fn with_limits(rate_limits: &Value) -> Result<Report, String> {
    read_report(&json!({ "rate_limits": rate_limits }))
}

fn read_report(report: &Value) -> Result<Report, String> {
    let line = json!({ "type": "assistant", "usage_report": report });
    read(format!("{{\"type\":\"system\"}}\n{line}\n").as_bytes())
}

fn row(change: &Value) -> Value {
    let mut row = json!({
        "kind": "session", "group": "session", "percent": 5,
        "resets_at": "2026-12-20T20:10:00+09:00", "scope": null,
        "severity": "normal", "is_active": false,
    });
    for (key, value) in change.as_object().unwrap() {
        row[key] = value.clone();
    }
    row
}

fn one(change: &Value) -> Limit {
    let report = with_limits(&json!({ "limits": [row(change)] })).unwrap();
    report.limits[0].clone()
}

#[test]
fn the_recorded_answer_has_every_row_in_its_order() {
    let recorded = Report {
        limits: vec![
            limit(LimitKind::FiveHours, "5 hours", 35, 1_797_765_000, false),
            limit(LimitKind::Week, "week", 52, 1_797_865_200, true),
            limit(LimitKind::Other, "week (Fable)", 0, 1_797_865_200, false),
        ],
        credits: Some(false),
    };
    assert_eq!(read(RECORDED.as_bytes()), Ok(recorded));
}

#[test]
fn a_row_that_nook_does_not_know_keeps_its_name_without_control_characters() {
    let unknown = one(&json!({
        "kind": "monthly_\u{1b}[31mall\u{7}",
        "scope": { "model": null, "surface": { "display_name": "\u{1b}]0;x\u{7}Web\n\u{9b}" } },
    }));
    assert_eq!(unknown.kind, LimitKind::Other);
    assert_eq!(unknown.name, "monthly all (Web)");
}

#[test]
fn a_limit_is_near_from_80_percent_on_or_if_the_report_says_so() {
    assert!(!one(&json!({ "percent": 79 })).is_near);
    assert!(one(&json!({ "percent": 80 })).is_near);
    assert!(one(&json!({ "percent": 10, "severity": "warning" })).is_near);
    let old = one(&json!({ "severity": null, "is_active": null, "resets_at": null }));
    assert!(!old.is_near && !old.is_active);
    assert_eq!(old.resets_at, None);
}

#[test]
fn an_answer_without_limits_is_no_report() {
    let without = r#"{"type":"result","local_command":"usage","result":"Estimated cost"}"#;
    assert_eq!(read(without.as_bytes()), Err(NO_PLAN.to_owned()));
    assert_eq!(
        read_report(&json!({ "rate_limits": null })),
        Err(NOT_FOUND_OUT.to_owned())
    );
    for rows in [json!(null), json!([])] {
        let limits = json!({ "limits": rows, "extra_usage": null });
        assert_eq!(with_limits(&limits), Err(NO_PLAN.to_owned()));
    }
}

#[test]
fn a_changed_shape_is_never_read_as_a_number() {
    let rows = [
        json!({ "percent": null }),
        json!({ "percent": "5" }),
        json!({ "percent": -1 }),
        json!({ "percent": 1e300 }),
        json!({ "kind": 5 }),
        json!({ "resets_at": "soon" }),
    ];
    for change in rows {
        let limits = json!({ "limits": [row(&json!({})), row(&change)] });
        assert_eq!(with_limits(&limits), Err(CHANGED.to_owned()), "{change}");
    }
    for limits in [json!({}), json!({ "limits": {} }), json!([]), json!(5)] {
        assert_eq!(with_limits(&limits), Err(CHANGED.to_owned()), "{limits}");
    }
    assert_eq!(read_report(&json!({})), Err(CHANGED.to_owned()));
    for output in ["", "5% used", "{}", "[1]\n"] {
        assert_eq!(read(output.as_bytes()), Err(CHANGED.to_owned()), "{output}");
    }
}

#[test]
fn the_template_allows_the_commands_of_the_gates_and_nothing_else_of_the_shell() {
    let args_after_the_mode = |commands: &[&str]| {
        let template = ClaudeCode.template(commands, &Sandbox::default());
        let root: toml::Table = template.parse().unwrap();
        let agent = &root["agent"][0];
        assert_eq!(agent["kind"].as_str(), Some(ClaudeCode.name()));
        assert_eq!(agent["command"].as_str(), Some(ClaudeCode.program()));
        let args = agent["args"].as_array().unwrap().iter();
        let args = args.map(|arg| arg.as_str().unwrap().to_owned());
        let after = args.skip_while(|arg| arg != "acceptEdits").skip(1);
        after.collect::<Vec<_>>()
    };
    assert_eq!(
        args_after_the_mode(&["cargo test", "npm run \"a b\""]),
        [
            "--allowedTools",
            "Bash(cargo test *)",
            "Bash(npm run \"a b\" *)",
            "--",
            "{prompt}"
        ]
    );
    assert_eq!(args_after_the_mode(&[]), ["--", "{prompt}"]);
}

#[test]
fn the_sandbox_of_the_template_opens_what_it_is_given() {
    let sandbox = Sandbox {
        hosts: vec!["a.io".to_owned()],
        write: vec!["~/a".to_owned(), "/b \"c\"".to_owned()],
        localhost: true,
    };
    let root: toml::Table = ClaudeCode.template(&[], &sandbox).parse().unwrap();
    let agent = &root["agent"][0];
    assert_eq!(agent["sandbox"].as_bool(), Some(true));
    assert_eq!(agent["sandbox_hosts"], vec!["a.io"].into());
    assert_eq!(agent["sandbox_write"], vec!["~/a", "/b \"c\""].into());
    assert_eq!(agent["sandbox_localhost"].as_bool(), Some(true));
}
