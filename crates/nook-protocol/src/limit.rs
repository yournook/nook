//! Time limits as a person writes and reads them, such as `45m`.
//!
//! The user can give a gate that did not finish more time for one task, which is [`GateLimit`]. The
//! `nook.toml` stays as it is.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::event::millis;

pub const MAX: Duration = Duration::from_hours(168);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateLimit {
    pub name: String,
    /// How long its check may take from now on.
    #[serde(rename = "timeout_ms", with = "millis")]
    pub timeout: Duration,
}

/// Such as `90s`, `10m`, or `2h`. It is greater than zero and not longer than [`MAX`].
pub fn parse(text: &str) -> Result<Duration, String> {
    let invalid = || {
        format!(
            "invalid duration {text:?}: expected a positive whole number followed by \
             s, m or h, such as \"90s\", \"10m\" or \"2h\""
        )
    };
    let mut chars = text.chars();
    let unit_secs: u64 = match chars.next_back() {
        Some('s') => 1,
        Some('m') => 60,
        Some('h') => 3600,
        _ => return Err(invalid()),
    };
    let digits = chars.as_str();
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    let too_long = || format!("invalid duration {text:?}: must not exceed 168h");
    let count: u64 = digits.parse().map_err(|_| too_long())?;
    if count == 0 {
        return Err(format!(
            "invalid duration {text:?}: must be greater than zero"
        ));
    }
    count
        .checked_mul(unit_secs)
        .map(Duration::from_secs)
        .filter(|duration| *duration <= MAX)
        .ok_or_else(too_long)
}

/// As [`parse`] reads it, in the largest unit that fits exactly: `45m`, `2h`, `90s`. A limit with a
/// part of a second, which no `nook.toml` has, is in milliseconds.
#[must_use]
pub fn show(limit: Duration) -> String {
    let secs = limit.as_secs();
    if limit.subsec_nanos() != 0 || secs == 0 {
        format!("{}ms", limit.as_millis())
    } else if secs.is_multiple_of(3600) {
        format!("{}h", secs / 3600)
    } else if secs.is_multiple_of(60) {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

/// What Nook suggests after a check did not finish within `limit`.
#[must_use]
pub fn suggested(limit: Duration) -> Duration {
    limit.saturating_mul(2).min(MAX)
}

#[cfg(test)]
mod tests;
