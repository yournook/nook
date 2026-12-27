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
mod tests;
