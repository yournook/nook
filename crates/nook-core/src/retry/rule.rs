//! The `[retry]` section: which failures of a task Nook retries by itself, and how often.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use strum::VariantArray as _;

use crate::event::millis;

/// Why a task stopped, if its agent could fix that by itself. The names are those of
/// `on` in `[retry]`.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    strum::Display,
    strum::IntoStaticStr,
    strum::VariantArray,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Failure {
    /// A gate did not pass.
    Check,
    /// The agent ran, and exited with a failure.
    Agent,
    /// The agent ran out of time.
    Timeout,
}

/// The settings of `[retry]`, merged from both files.
///
/// They are stored with each task in [`ConfigRecorded`](crate::event::ConfigRecorded), so the
/// rules for fields in [`crate::event`] apply to them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryRule {
    /// How often Nook retries one task by itself. 0 turns that off.
    pub max: u32,
    /// How long it waits before the first retry of a task. Before each next one, it waits
    /// twice as long as before the last one.
    #[serde(rename = "wait_ms", with = "millis")]
    pub wait: Duration,
    /// The failures that are retried.
    pub on: Vec<Failure>,
}

impl Default for RetryRule {
    fn default() -> Self {
        Self {
            max: 0,
            wait: Duration::from_mins(1),
            on: Failure::VARIANTS.to_vec(),
        }
    }
}

impl RetryRule {
    /// Whether no task is retried.
    pub(crate) fn is_off(&self) -> bool {
        self.max == 0
    }

    /// How long to wait before the next retry of a task that `had` some.
    pub(crate) fn wait_after(&self, had: u32) -> Duration {
        self.wait.saturating_mul(2_u32.saturating_pow(had))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::RetryRule;

    #[test]
    fn each_retry_waits_twice_as_long_as_the_one_before() {
        let rule = RetryRule {
            wait: Duration::from_secs(90),
            ..RetryRule::default()
        };
        let waits = [0, 1, 2, 3].map(|had| rule.wait_after(had).as_secs());
        assert_eq!(waits, [90, 180, 360, 720]);
        assert!(rule.wait_after(u32::MAX) >= rule.wait_after(31));
    }
}
