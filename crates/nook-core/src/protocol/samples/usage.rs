//! The examples of the messages of `usage`.

use std::time::{Duration, UNIX_EPOCH};

use nook_agent::Kind;

use crate::account::AccountList;
use crate::protocol::samples::Samples;
use crate::protocol::samples::account::sample_accounts;
use crate::protocol::{Request, Response};
use crate::usage::{Answer, Finding, Limit, LimitKind, Report, Usage};

fn sample_usage(finding: Finding) -> Usage {
    Usage {
        answer: Some(Answer {
            at: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            finding,
        }),
        ..Usage::unknown(Kind::of_template())
    }
}

pub(crate) fn all() -> Samples {
    let reported = sample_usage(Finding::Reported(Report {
        limits: vec![
            Limit {
                kind: LimitKind::FiveHours,
                name: "5 hours".to_owned(),
                percent: 85,
                resets_at: Some(UNIX_EPOCH + Duration::from_hours(472_225)),
                is_active: true,
                is_near: true,
            },
            Limit {
                kind: LimitKind::Other,
                name: "week (Fable)".to_owned(),
                percent: 0,
                resets_at: None,
                is_active: false,
                is_near: false,
            },
        ],
        credits: Some(false),
    }));
    let failed = sample_usage(Finding::Unavailable {
        reason: "The agent exited with code 1.".to_owned(),
        earlier: None,
    });
    let usages = Kind::all().map(|kind| Usage {
        asking: true,
        ..Usage::unknown(kind)
    });
    let answers = [reported, failed, sample_usage(Finding::NotUsed)];
    let mut responses = vec![Response::Usage {
        usages: usages.collect(),
        accounts: sample_accounts(),
    }];
    responses.extend(answers.map(|usage| Response::Usage {
        usages: vec![usage],
        accounts: AccountList::default(),
    }));
    responses.push(Response::RefreshRequested);
    Samples {
        requests: vec![Request::WatchUsage, Request::RefreshUsage],
        responses,
        ..Samples::default()
    }
}
