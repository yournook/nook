//! What the daemon does for a client that wants to know the usage. The requests for it have
//! no fields.

use std::sync::Arc;

#[cfg(doc)]
use crate::protocol::Request;
use crate::protocol::{Reply, Response};
use crate::usage::Meter;

/// The answer to [`Request::WatchUsage`]. Follows how much of the plan of Claude Code is
/// used, and takes over the connection. It answers with [`Response::Usage`], again and
/// again. The usage is found out only while someone watches, and once the daemon runs.
pub(crate) fn watch(meter: &Arc<Meter>) -> Reply {
    Reply::Usage(meter.watch())
}

/// The answer to [`Request::RefreshUsage`]. Asks Claude Code for the usage now. It answers
/// [`Response::RefreshRequested`] without waiting for it. Those who watch get what comes of
/// it. Nothing happens if it is being asked already, or if no client watches.
pub(crate) fn refresh(meter: &Meter) -> Response {
    meter.refresh();
    Response::RefreshRequested
}

#[cfg(test)]
pub(crate) mod samples {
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
}
