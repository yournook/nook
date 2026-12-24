//! The usage of Claude Code.

use std::time::Duration;

use nook_core::task::LimitStop;
use nook_core::usage::{
    Answer as UsageAnswer, Earlier, Finding, Limit, LimitKind, ReachedLimit, Report, Usage,
};

use super::*;

/// What the daemon has just found out about the usage.
pub(crate) fn found(finding: Finding) -> Usage {
    Usage {
        asking: false,
        answer: Some(UsageAnswer { at: now(), finding }),
    }
}

/// What the daemon says if Claude Code has no plan.
pub(crate) fn no_plan() -> Usage {
    found(Finding::Unavailable {
        reason: "Claude Code reports no limits. That takes a login with a plan, not an API key, \
                 and a recent version of Claude Code."
            .to_owned(),
        earlier: None,
    })
}

/// What the daemon says while it asks Claude Code for the first time.
pub(crate) fn first_try() -> Usage {
    Usage {
        asking: true,
        answer: None,
    }
}

/// What the daemon says if a try has just failed, so long after Claude Code told the
/// numbers of [`usage`].
pub(crate) fn failed_after(age: Duration, shares: [u32; 2]) -> Usage {
    let Some(UsageAnswer {
        finding: Finding::Reported(report),
        ..
    }) = usage(shares).answer
    else {
        unreachable!()
    };
    found(Finding::Unavailable {
        reason: "Claude Code did not answer within 120s.".to_owned(),
        earlier: Some(Earlier {
            at: now() - age,
            report,
        }),
    })
}

/// The task `id`, whose agent stopped a minute ago at a limit of this `kind` that ends
/// `after` this long.
pub(crate) fn at_limit(id: u64, kind: LimitKind, after: Duration) -> Task {
    let task = task(id, TaskState::Error, "usage limit", 60);
    Task {
        stopped_at_limit: Some(LimitStop {
            limit: ReachedLimit {
                kind,
                ends_at: now() + after,
            },
            at: task.state_since,
        }),
        ..task
    }
}

/// The usage with these shares of the 5 hours and of the week, which is the active one.
pub(crate) fn usage([five_hours, week]: [u32; 2]) -> Usage {
    let limit = |kind, name: &str, percent, minutes| Limit {
        kind,
        name: name.to_owned(),
        percent,
        resets_at: Some(now() + Duration::from_mins(minutes)),
        is_active: kind == LimitKind::Week,
        is_near: percent >= 80,
    };
    let (session, rest) = (3 * 60 + 41, 32 * 60);
    found(Finding::Reported(Report {
        limits: vec![
            limit(LimitKind::FiveHours, "5 hours", five_hours, session),
            limit(LimitKind::Week, "week", week, rest),
            limit(LimitKind::Other, "week (Fable)", 0, rest),
        ],
        credits: Some(false),
    }))
}
