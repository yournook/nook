//! How much of a plan is used, as every kind of agent tells it.

use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::Kind;

/// From which share on a limit is near, in percent.
pub(crate) const NEAR: u32 = 80;

/// What an agent told. Its texts have no control characters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// The limits of the plan, in the order of the agent.
    pub limits: Vec<Limit>,
    /// Whether credits pay for what goes over the limits, or `None` if the plan has no
    /// credits.
    pub credits: Option<bool>,
}

/// One limit of the plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limit {
    /// Which one it is.
    pub kind: LimitKind,
    /// What it is called, such as `week (Fable)`.
    pub name: String,
    /// The share that is used.
    pub percent: u32,
    /// When it starts again from 0, if that is known.
    #[serde(rename = "resets_at_ms", with = "maybe_unix_millis")]
    pub resets_at: Option<SystemTime>,
    /// Whether it is the one to show if there is room for only one.
    pub is_active: bool,
    /// Whether the user should notice it.
    pub is_near: bool,
}

impl Limit {
    /// Whether its window has ended by `now`, so that [`Limit::percent`] is old.
    #[must_use]
    pub fn is_over(&self, now: SystemTime) -> bool {
        self.resets_at.is_some_and(|at| at <= now)
    }
}

/// `share`, which an agent told, in whole percent, or `None` if it cannot be a share.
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

/// A limit that is reached, at which an agent stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReachedLimit {
    /// Which kind of agent stopped. Agents of another kind have another plan and can go on.
    pub agent: Kind,
    /// Which one it is.
    pub kind: LimitKind,
    /// From when on an agent can work again.
    #[serde(rename = "ends_at_ms", with = "unix_millis")]
    pub ends_at: SystemTime,
}

/// The limits that Nook tells apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitKind {
    /// That of 5 hours.
    FiveHours,
    /// That of a week, for all models.
    Week,
    /// Any other, also one that Nook does not know.
    Other,
}

/// Stores a time as a whole number of milliseconds since the epoch.
mod unix_millis {
    use std::time::SystemTime;

    use jiff::Timestamp;
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};

    pub(super) fn serialize<S: Serializer>(
        time: &SystemTime,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let time = Timestamp::try_from(*time).map_err(ser::Error::custom)?;
        time.as_millisecond().serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<SystemTime, D::Error> {
        let time = Timestamp::from_millisecond(i64::deserialize(deserializer)?);
        time.map(Into::into).map_err(de::Error::custom)
    }
}

/// Stores a time that may be missing as a whole number of milliseconds since the epoch.
mod maybe_unix_millis {
    use std::time::SystemTime;

    use jiff::Timestamp;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[expect(clippy::ref_option, reason = "serde calls it with a reference")]
    pub(super) fn serialize<S: Serializer>(
        time: &Option<SystemTime>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        time.and_then(|time| Timestamp::try_from(time).ok())
            .map(Timestamp::as_millisecond)
            .serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<SystemTime>, D::Error> {
        let millis = Option::<i64>::deserialize(deserializer)?;
        Ok(millis
            .and_then(|millis| Timestamp::from_millisecond(millis).ok())
            .map(Into::into))
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use serde_json::json;

    use super::{Limit, LimitKind};

    #[test]
    fn a_limit_is_over_from_its_time_on_and_reads_back_as_it_was_written() {
        let at = UNIX_EPOCH + Duration::from_millis(1_700_000_000_123);
        let limit = |resets_at| Limit {
            kind: LimitKind::Week,
            name: "week".to_owned(),
            percent: 5,
            resets_at,
            is_active: true,
            is_near: false,
        };
        assert!(limit(Some(at)).is_over(at));
        assert!(!limit(Some(at)).is_over(at.checked_sub(Duration::from_millis(1)).unwrap()));
        assert!(!limit(None).is_over(at));

        for (time, millis) in [
            (Some(at), json!(1_700_000_000_123_u64)),
            (None, json!(null)),
        ] {
            let written = serde_json::to_value(limit(time)).unwrap();
            assert_eq!(written["resets_at_ms"], millis);
            let read: Limit = serde_json::from_value(written).unwrap();
            assert_eq!(read, limit(time));
        }
    }
}
