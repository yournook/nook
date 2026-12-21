//! Time limits as a person writes and reads them: a positive whole number with
//! `s`, `m`, or `h`, such as `45m`.
//!
//! A gate that did not finish within its limit can go on with more time, which
//! the user gives for one task. [`GateLimit`] is that limit. It applies to the
//! runs of that task only, and `nook.toml` stays as it is.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::event::millis;

/// The longest limit there is.
pub const MAX: Duration = Duration::from_hours(168);

/// The limit that a person gave a gate of one task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateLimit {
    /// The name of the gate.
    pub name: String,
    /// How long its check may take from now on.
    #[serde(rename = "timeout_ms", with = "millis")]
    pub timeout: Duration,
}

/// Reads a limit such as `90s`, `10m`, or `2h`. It is greater than zero and not
/// longer than [`MAX`].
///
/// # Errors
///
/// Returns what is wrong with `text`, for a person to read.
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

/// `limit` as [`parse`] reads it, in the largest unit that fits exactly: `45m`,
/// `2h`, `90s`. A limit with a part of a second, which no `nook.toml` has, is in
/// milliseconds.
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

/// The limit that Nook suggests after a check did not finish within `limit`:
/// twice as long, but not longer than [`MAX`].
#[must_use]
pub fn suggested(limit: Duration) -> Duration {
    limit.saturating_mul(2).min(MAX)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{parse, show, suggested};

    #[test]
    fn a_limit_is_shown_in_the_largest_unit_that_fits_and_reads_back() {
        for (secs, text) in [
            (1, "1s"),
            (59, "59s"),
            (60, "1m"),
            (61, "61s"),
            (2700, "45m"),
            (3599, "3599s"),
            (3600, "1h"),
            (5400, "90m"),
            (7200, "2h"),
            (604_800, "168h"),
        ] {
            let limit = Duration::from_secs(secs);
            assert_eq!(show(limit), text);
            assert_eq!(parse(text), Ok(limit));
        }
        assert_eq!(show(Duration::from_millis(1500)), "1500ms");
        assert_eq!(show(Duration::ZERO), "0ms");
    }

    #[test]
    fn the_suggestion_is_twice_the_limit_up_to_a_week() {
        let hours = Duration::from_hours;
        assert_eq!(suggested(Duration::from_mins(45)), Duration::from_mins(90));
        assert_eq!(suggested(hours(84)), hours(168));
        assert_eq!(suggested(hours(85)), hours(168));
        assert_eq!(suggested(hours(168)), hours(168));
    }
}
