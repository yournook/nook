//! The usage of Claude Code and of Codex.

use std::time::Duration;

use nook_core::config::Kind;
use nook_core::task::LimitStop;
use nook_core::usage::{
    Answer as UsageAnswer, Earlier, Finding, Limit, LimitKind, ReachedLimit, Report, Usage,
};

use super::*;

pub(crate) fn codex() -> Kind {
    "codex".parse().unwrap()
}

/// What the daemon has just found out about the usage of `kind`.
pub(crate) fn found_of(kind: Kind, finding: Finding) -> Usage {
    Usage {
        answer: Some(UsageAnswer { at: now(), finding }),
        ..Usage::unknown(kind)
    }
}

/// What the daemon has just found out about the usage of Claude Code, the only kind here.
pub(crate) fn found(finding: Finding) -> Vec<Usage> {
    vec![found_of(Kind::of_template(), finding)]
}

/// What the daemon says if Claude Code has no plan.
pub(crate) fn no_plan() -> Vec<Usage> {
    found(Finding::Unavailable {
        reason: "Claude Code reports no limits. That takes a login with a plan, not an API key, \
                 and a recent version of Claude Code."
            .to_owned(),
        earlier: None,
    })
}

/// What the daemon says while it asks an agent of `kind` for the first time.
pub(crate) fn first_try_of(kind: Kind) -> Usage {
    Usage {
        asking: true,
        ..Usage::unknown(kind)
    }
}

/// What the daemon says while it asks Claude Code for the first time.
pub(crate) fn first_try() -> Vec<Usage> {
    vec![first_try_of(Kind::of_template())]
}

/// What the daemon says if a try has just failed, so long after Claude Code told the
/// numbers of [`usage`].
pub(crate) fn failed_after(age: Duration, shares: [u32; 2]) -> Vec<Usage> {
    let Some(UsageAnswer {
        finding: Finding::Reported(report),
        ..
    }) = usage(shares).remove(0).answer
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

/// The task `id`, whose agent of `agent` stopped a minute ago at a limit of this `kind` that
/// ends `after` this long.
pub(crate) fn at_limit_of(agent: Kind, id: u64, kind: LimitKind, after: Duration) -> Task {
    let task = task(id, TaskState::Error, "usage limit", 60);
    Task {
        stopped_at_limit: Some(LimitStop {
            limit: ReachedLimit {
                agent,
                kind,
                ends_at: Some(now() + after),
            },
            at: task.state_since,
            account: None,
            is_last_end: true,
        }),
        ..task
    }
}

/// The same for Claude Code.
pub(crate) fn at_limit(id: u64, kind: LimitKind, after: Duration) -> Task {
    at_limit_of(Kind::of_template(), id, kind, after)
}

fn limit(kind: LimitKind, name: &str, percent: u32, minutes: u64) -> Limit {
    Limit {
        kind,
        name: name.to_owned(),
        percent,
        resets_at: Some(now() + Duration::from_mins(minutes)),
        is_active: false,
        is_near: percent >= 80,
    }
}

/// The usage with these shares of the 5 hours and of the week, which is the active one.
pub(crate) fn usage([five_hours, week]: [u32; 2]) -> Vec<Usage> {
    let (session, rest) = (3 * 60 + 41, 32 * 60);
    found(Finding::Reported(Report {
        limits: vec![
            limit(LimitKind::FiveHours, "5 hours", five_hours, session),
            Limit {
                is_active: true,
                ..limit(LimitKind::Week, "week", week, rest)
            },
            limit(LimitKind::Other, "week (Fable)", 0, rest),
        ],
        credits: Some(false),
    }))
}

/// The usage of Codex with these shares of the 5 hours, which is the active one, and of the
/// week.
pub(crate) fn usage_of_codex([five_hours, week]: [u32; 2]) -> Usage {
    let report = Report {
        limits: vec![
            Limit {
                is_active: true,
                ..limit(LimitKind::FiveHours, "5 hours", five_hours, 2 * 60 + 10)
            },
            limit(LimitKind::Week, "week", week, 99 * 60),
        ],
        credits: None,
    };
    found_of(codex(), Finding::Reported(report))
}

/// The usage of both with these shares.
pub(crate) fn usage_of_both(claude_code: [u32; 2], in_codex: [u32; 2]) -> Vec<Usage> {
    let mut all = usage(claude_code);
    all.push(usage_of_codex(in_codex));
    all
}

/// The screens with the usage of two kinds of agents: far from their limits, one near them,
/// one at a limit, and the dialog.
pub(crate) fn usage_of_two_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let with = |usage, keys: &str| {
        let (tasks, results) = like_the_design();
        let mut app = app(scheme, tasks);
        app.spaces.shown_mut().select(results.details.task.id);
        app.settle_details();
        render(&mut app, size.0, size.1);
        give_results(&mut app, results);
        app.usage = Some(usage);
        press_keys(&mut app, keys);
        app
    };
    vec![
        ("usage-two", with(usage_of_both([5, 49], [30, 12]), "")),
        ("usage-two-near", with(usage_of_both([5, 49], [85, 12]), "")),
        (
            "usage-two-limit",
            with(usage_of_both([5, 49], [100, 40]), ""),
        ),
        (
            "usage-two-dialog",
            with(usage_of_both([5, 49], [100, 40]), "u"),
        ),
    ]
}

#[test]
fn the_usage_of_two_kinds_is_side_by_side_or_that_of_the_one_that_needs_it_most() {
    crate::golden::golden_screens(&crate::golden::ALL, usage_of_two_screens);
}
