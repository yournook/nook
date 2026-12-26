//! What the transcript of Claude Code says about its end, see section 1.7 of
//! `docs/agent-behavior.md`.

use jiff::Timestamp;
use serde::Deserialize;
use serde_json::Value;

use crate::{Kind, LimitKind, ReachedLimit};

use super::ClaudeCode;

/// A line of the conversation. The others have another `type`, such as `system`.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Line {
    User,
    Assistant(Reply),
}

/// An answer of the model, or an error that Claude Code shows in its place.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reply {
    #[serde(default)]
    is_api_error_message: bool,
    api_error: Option<String>,
    /// Its shape depends on the error.
    #[serde(default)]
    api_error_params: Value,
}

#[derive(Debug, Deserialize)]
struct Params {
    rate_limit_info: Info,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Info {
    status: String,
    /// In seconds since the epoch. Without a number that is a time, the limit is there all the same.
    #[serde(default)]
    resets_at: Value,
    rate_limit_type: String,
}

/// The limit in the last line of the conversation, if one was reached there. The agent did not
/// end because of a limit further up, because the conversation went on after it.
pub(super) fn reached_limit(transcript: &[u8]) -> Option<ReachedLimit> {
    let mut lines = transcript.rsplit(|&byte| byte == b'\n');
    let Line::Assistant(reply) = lines.find_map(|line| serde_json::from_slice(line).ok())? else {
        return None;
    };
    // Its `error` is only `rate_limit`, which can also mean to wait for a moment.
    if !reply.is_api_error_message || reply.api_error.as_deref() != Some("usage_limit_reached") {
        return None;
    }
    let params = Params::deserialize(reply.api_error_params).ok()?;
    let info = params.rate_limit_info;
    if info.status != "rejected" {
        return None;
    }
    let ends_at = { info.resets_at.as_i64() }.and_then(|at| Timestamp::from_second(at).ok());
    Some(ReachedLimit {
        agent: Kind::new(&ClaudeCode),
        kind: match info.rate_limit_type.as_str() {
            "five_hour" => LimitKind::FiveHours,
            "seven_day" => LimitKind::Week,
            _ => LimitKind::Other,
        },
        ends_at: ends_at.map(Into::into),
    })
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;
    use serde_json::{Value, json};

    use super::reached_limit;
    use crate::{Kind, LimitKind, ReachedLimit};

    /// What Claude Code 2.1.311 wrote at a limit, without what is not about it.
    const RECORDED: &str = include_str!("../../../nook-core/tests/fixtures/claude-limit.jsonl");

    fn read(lines: &[&str]) -> Option<ReachedLimit> {
        reached_limit(lines.join("\n").as_bytes())
    }

    /// The recorded line with `value` at `pointer`.
    fn with(pointer: &str, value: Value) -> String {
        let mut line: Value = serde_json::from_str(RECORDED).unwrap();
        *line.pointer_mut(pointer).unwrap() = value;
        line.to_string()
    }

    fn limit(kind: LimitKind) -> ReachedLimit {
        ReachedLimit {
            agent: "claude-code".parse::<Kind>().unwrap(),
            kind,
            ends_at: Some(Timestamp::from_second(1_793_595_600).unwrap().into()),
        }
    }

    #[test]
    fn a_limit_is_the_reason_only_if_the_conversation_ends_with_it() {
        let user = r#"{"type":"user","message":{"content":"go on"}}"#;
        let reply = r#"{"type":"assistant","message":{"content":[]}}"#;
        let other = r#"{"type":"system","subtype":"turn_duration"}"#;
        let reached = Some(limit(LimitKind::FiveHours));

        assert_eq!(read(&[RECORDED]), reached);
        let cut_off = "ant\"}";
        assert_eq!(read(&[cut_off, user, reply, RECORDED, other, ""]), reached);
        for after in [user, reply] {
            assert_eq!(read(&[RECORDED, after]), None, "{after}");
        }
        assert_eq!(read(&[]), None);
    }

    #[test]
    fn each_limit_has_its_kind() {
        for (name, kind) in [
            ("five_hour", LimitKind::FiveHours),
            ("seven_day", LimitKind::Week),
            ("seven_day_opus", LimitKind::Other),
            ("one_that_is_new", LimitKind::Other),
        ] {
            let pointer = "/apiErrorParams/rate_limit_info/rateLimitType";
            let line = with(pointer, json!(name));
            assert_eq!(read(&[&line]), Some(limit(kind)), "{name}");
        }
    }

    #[test]
    fn what_does_not_prove_a_limit_is_none() {
        for (pointer, value) in [
            ("/type", json!("system")),
            ("/isApiErrorMessage", json!(false)),
            ("/apiError", json!("overloaded")),
            ("/apiError", json!(null)),
            ("/apiErrorParams", json!(null)),
            ("/apiErrorParams/rate_limit_info", json!({})),
            ("/apiErrorParams/rate_limit_info/status", json!("allowed")),
        ] {
            let line = with(pointer, value.clone());
            assert_eq!(read(&[&line]), None, "{pointer} {value}");
        }
    }

    #[test]
    fn a_limit_whose_end_is_no_time_is_still_the_reason() {
        let expected = Some(ReachedLimit {
            ends_at: None,
            ..limit(LimitKind::FiveHours)
        });
        for value in [json!(null), json!(i64::MAX), json!("soon"), json!(1.5)] {
            let line = with("/apiErrorParams/rate_limit_info/resetsAt", value.clone());
            assert_eq!(read(&[&line]), expected, "{value}");
        }
        let without = RECORDED.replace("\"resetsAt\"", "\"endsAt\"");
        assert_ne!(without, RECORDED);
        assert_eq!(read(&[&without]), expected);
    }
}
