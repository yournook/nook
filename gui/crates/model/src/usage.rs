//! How much of the plans of the agents is used, in the words of the terminal UI.

use std::time::SystemTime;

use nook_protocol::usage::{Finding, Limit, LimitKind, Usage};
use nook_words::{said_by_daemon, say};

use crate::clean::{one_line, sentence};

/// For one row, such as `claude 5% 3h41m 49% 1d8h`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Short {
    pub name: String,
    /// The 5 hours and the week, or what the agent marks if it has neither.
    pub shares: Vec<Share>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    /// Such as `5 hours`.
    pub name: String,
    pub percent: u32,
    /// Until it starts again from 0, such as `3h41m`.
    pub left: Option<String>,
    /// The person should notice it.
    pub is_near: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Whole {
    pub name: String,
    pub shares: Vec<Share>,
    /// Why there are no numbers, or why they are old.
    pub says: Option<String>,
}

/// `None` if nobody uses this agent, or if it has not told numbers that are still true.
#[must_use]
pub fn short(usage: &Usage, now: SystemTime) -> Option<Short> {
    let (_, report) = usage.numbers(now).filter(|_| usage.is_used())?;
    let limits = || report.limits.iter().filter(|limit| !limit.is_over(now));
    let both = [LimitKind::FiveHours, LimitKind::Week].into_iter();
    let mut shown: Vec<&Limit> = both
        .filter_map(|kind| limits().find(|limit| limit.kind == kind))
        .collect();
    if shown.is_empty() {
        shown.extend(limits().find(|limit| limit.is_active));
    }
    Some(Short {
        name: usage.kind.program().to_owned(),
        shares: shown.into_iter().map(|limit| share(limit, now)).collect(),
    })
}

/// For a dialog. `None` if nobody uses this agent.
#[must_use]
pub fn whole(usage: &Usage, now: SystemTime) -> Option<Whole> {
    if !usage.is_used() {
        return None;
    }
    let report = usage.last_told().map(|(_, report)| report);
    let limits = report.iter().flat_map(|report| &report.limits);
    let limits = limits.filter(|limit| !limit.is_over(now));
    let says = match usage.answer.as_ref().map(|answer| &answer.finding) {
        None => Some(say!("The agent is being asked.").to_owned()),
        Some(Finding::Unavailable { reason, .. }) => {
            Some(sentence(&one_line(&said_by_daemon(reason))))
        }
        Some(Finding::Reported(_) | Finding::NotUsed) => None,
    };
    Some(Whole {
        name: usage.kind.title().to_owned(),
        shares: limits.map(|limit| share(limit, now)).collect(),
        says,
    })
}

fn share(limit: &Limit, now: SystemTime) -> Share {
    Share {
        name: match limit.kind {
            LimitKind::FiveHours => say!("5 hours").to_owned(),
            LimitKind::Week => say!("Week").to_owned(),
            LimitKind::Other => sentence(&one_line(&limit.name)),
        },
        percent: limit.percent,
        left: limit.resets_at.map(|at| left(at, now)),
        is_near: limit.is_near,
    }
}

/// In its two largest units: `1d8h`, `3h41m`, `12m`.
fn left(at: SystemTime, now: SystemTime) -> String {
    let minutes = at.duration_since(now).map_or(0, |left| left.as_secs() / 60);
    let (hours, days) = (minutes / 60, minutes / (60 * 24));
    match minutes {
        0 => say!("<1m").to_owned(),
        _ if days > 0 => say!("{days}d{hours}h", days, hours = hours % 24),
        _ if hours > 0 => say!("{hours}h{minutes}m", hours, minutes = minutes % 60),
        _ => say!("{minutes}m", minutes),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::left;

    #[test]
    fn the_time_that_is_left_has_two_units() {
        let now = SystemTime::UNIX_EPOCH;
        for (minutes, expected) in [
            (0, "<1m"),
            (12, "12m"),
            (221, "3h41m"),
            (32 * 60 + 5, "1d8h"),
        ] {
            assert_eq!(left(now + Duration::from_secs(minutes * 60), now), expected);
        }
    }
}
