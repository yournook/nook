//! The `[retry]` section: which failures Nook retries by itself, and how often.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use strum::VariantArray as _;

use crate::event::millis;

/// The names are those of `on` in `[retry]`.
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
    Check,
    Agent,
    Timeout,
}

/// Stored with each task in [`ConfigRecorded`](crate::event::ConfigRecorded), so the rules for
/// fields in [`crate::event`] apply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryRule {
    /// 0 turns the automatic retries off.
    pub max: u32,
    /// Before the first retry of a task. Each next one waits twice as long as the last one.
    #[serde(rename = "wait_ms", with = "millis")]
    pub wait: Duration,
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
    pub(crate) fn is_off(&self) -> bool {
        self.max == 0
    }

    pub(crate) fn wait_after(&self, had: u32) -> Duration {
        self.wait.saturating_mul(2_u32.saturating_pow(had))
    }
}

#[cfg(test)]
mod tests;
