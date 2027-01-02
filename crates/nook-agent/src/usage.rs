//! How much of a plan is used, in one form for all agents.

use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::Kind;

/// From which share on a limit is near, in percent.
pub(crate) const NEAR: u32 = 80;

/// Its texts have no control characters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// In the order of the agent.
    pub limits: Vec<Limit>,
    /// Whether credits pay for what goes over the limits, or `None` if the plan has no
    /// credits.
    pub credits: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limit {
    pub kind: LimitKind,
    /// Such as `week (Fable)`.
    pub name: String,
    pub percent: u32,
    /// When the share starts again from 0.
    #[serde(rename = "resets_at_ms", with = "maybe_unix_millis")]
    pub resets_at: Option<SystemTime>,
    /// Whether it is the one to show if there is room for only one.
    pub is_active: bool,
    /// Whether the user should notice it.
    pub is_near: bool,
}

impl Limit {
    /// [`Limit::percent`] is old then.
    #[must_use]
    pub fn is_over(&self, now: SystemTime) -> bool {
        self.resets_at.is_some_and(|at| at <= now)
    }
}

/// `None` if it cannot be a share.
pub(crate) fn whole_percent(share: f64) -> Option<u32> {
    if !(0.0..=f64::from(u16::MAX)).contains(&share) {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it is in the range"
    )]
    let percent = share.round() as u32;
    Some(percent)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReachedLimit {
    /// Agents of another kind have another plan and can go on.
    pub agent: Kind,
    pub kind: LimitKind,
    /// `None` if the agent did not say it.
    #[serde(rename = "ends_at_ms", with = "maybe_unix_millis")]
    pub ends_at: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitKind {
    FiveHours,
    Week,
    /// Also one that Nook does not know.
    Other,
}

/// In whole milliseconds since the epoch.
pub(crate) mod maybe_unix_millis {
    use std::time::SystemTime;

    use jiff::Timestamp;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[expect(clippy::ref_option, reason = "serde calls it with a reference")]
    pub(crate) fn serialize<S: Serializer>(
        time: &Option<SystemTime>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        time.and_then(|time| Timestamp::try_from(time).ok())
            .map(Timestamp::as_millisecond)
            .serialize(serializer)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<SystemTime>, D::Error> {
        let millis = Option::<i64>::deserialize(deserializer)?;
        Ok(millis
            .and_then(|millis| Timestamp::from_millisecond(millis).ok())
            .map(Into::into))
    }
}

#[cfg(test)]
mod tests;
