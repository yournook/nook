//! The examples of the messages of `usage`.

use std::time::{Duration, UNIX_EPOCH};

use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};
use crate::usage::{Answer, Finding, Limit, LimitKind, Report, Usage};

fn sample_usage(finding: Finding) -> Response {
    Response::Usage(Usage {
        asking: false,
        answer: Some(Answer {
            at: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            finding,
        }),
    })
}

pub(crate) fn all() -> Samples {
    Samples {
        requests: vec![Request::WatchUsage, Request::RefreshUsage],
        responses: vec![
            Response::Usage(Usage {
                asking: true,
                answer: None,
            }),
            sample_usage(Finding::Reported(Report {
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
            })),
            sample_usage(Finding::Unavailable {
                reason: "Claude Code exited with code 1.".to_owned(),
                earlier: None,
            }),
            sample_usage(Finding::NotUsed),
            Response::RefreshRequested,
        ],
        ..Samples::default()
    }
}
