//! The examples of every message. Those of the requests and responses of a feature are in a
//! file here, and those of its events next to its code. The golden files are made of them.

mod account;
mod behind;
mod changes;
mod ci_rerun;
mod conversation;
mod decision;
mod earlier;
mod file_plan;
pub(crate) mod fix;
pub(crate) mod group;
pub(crate) mod issue;
mod lead;
mod limit_wait;
mod note_issue;
mod operation;
mod project;
mod project_history;
mod prompt;
mod pull_request;
pub(crate) mod queue;
mod recheck;
mod restart;
mod resume;
mod retry;
pub(crate) mod retry_stop;
mod run_all;
pub(crate) mod status;
mod task;
mod task_log;
mod timeline;
mod usage;

use std::time::{Duration, UNIX_EPOCH};

use super::{ErrorCode, PROTOCOL_VERSION, Request, Response, SessionInput};
use crate::event::{Event, RecordedEvent};
use crate::task::TaskId;

/// The examples of one feature.
#[derive(Default)]
pub(crate) struct Samples {
    pub(crate) requests: Vec<Request>,
    /// What an attached client sends, which only a session has.
    pub(crate) inputs: Vec<SessionInput>,
    /// The responses, with the events of the feature.
    pub(crate) responses: Vec<Response>,
}

impl Samples {
    /// Those of a feature that has nothing but events.
    fn of_events(responses: Vec<Response>) -> Self {
        Self {
            responses,
            ..Self::default()
        }
    }
}

/// The examples of every feature, each with the name of its golden file.
#[rustfmt::skip]
pub(super) fn features() -> Vec<(&'static str, Samples)> {
    vec![
        // One line for each feature, sorted by name.
        ("account", account::all()),
        ("agent", Samples::of_events(crate::agent::event::samples::all())),
        ("behind", behind::all()),
        ("by_hand", Samples::of_events(crate::by_hand::event::samples::all())),
        ("changes", changes::all()),
        ("check", Samples::of_events(crate::check::event::samples::all())),
        ("ci_rerun", ci_rerun::all()),
        ("closing", Samples::of_events(crate::pull_request::closing::samples::all())),
        ("commit", Samples::of_events(crate::commit::event::samples::all())),
        ("config", Samples::of_events(crate::config::event::samples::all())),
        ("conversation", conversation::all()),
        ("decision", decision::all()),
        ("during", Samples::of_events(crate::during::event::samples::all())),
        ("earlier", earlier::all()),
        ("file_plan", file_plan::all()),
        ("fix", fix::all()),
        ("group", group::all()),
        ("issue", issue::all()),
        ("judgment", Samples::of_events(crate::judgment::event::samples::all())),
        ("lead", lead::all()),
        ("left", Samples::of_events(crate::left::event::samples::all())),
        ("limit_wait", limit_wait::all()),
        ("next_start", Samples::of_events(crate::next_start::event::samples::all())),
        ("note", Samples::of_events(crate::note::event::samples::all())),
        ("note_issue", note_issue::all()),
        ("operation", operation::all()),
        ("prepared", Samples::of_events(crate::prepared::event::samples::all())),
        ("project", project::all()),
        ("project_history", project_history::all()),
        ("projects", crate::project::protocol::samples::all()),
        ("prompt", prompt::all()),
        ("pull_request", pull_request::all()),
        ("queue", queue::all()),
        ("reach", Samples::of_events(crate::reach::event::samples::all())),
        ("recheck", recheck::all()),
        ("recovery", Samples::of_events(crate::recovery::event::samples::all())),
        ("refs", Samples::of_events(crate::refs::event::samples::all())),
        ("restart", restart::all()),
        ("resume", resume::all()),
        ("retry", retry::all()),
        ("retry_stop", retry_stop::all()),
        ("risk", Samples::of_events(crate::judgment::risk::event::samples::all())),
        ("run_all", run_all::all()),
        ("shared", shared()),
        ("start", Samples::of_events(crate::start::event::samples::all())),
        ("status", status::all()),
        ("subscription", crate::subscription::protocol::samples::all()),
        ("taken_in", Samples::of_events(crate::taken_in::event::samples::all())),
        ("task", task::all()),
        ("task_log", task_log::all()),
        ("task_text", crate::task_text::samples::all()),
        ("terminal", crate::terminal::protocol::samples::all()),
        ("timeline", timeline::all()),
        ("trial", crate::trial::protocol::samples::all()),
        ("usage", usage::all()),
        ("worktree", crate::worktree::protocol::samples::all()),
    ]
}

/// Those of what several features share: the handshake, `ping`, and every error code.
fn shared() -> Samples {
    Samples {
        requests: vec![
            Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
            Request::Ping,
        ],
        responses: vec![
            Response::Welcome {
                protocol: PROTOCOL_VERSION,
                version: "0.1.0".to_owned(),
            },
            Response::Pong,
            Response::error(ErrorCode::RequestFailed, "no task 7"),
            Response::error(ErrorCode::InvalidJson, "expected value at line 1 column 1"),
            Response::error(ErrorCode::InvalidRequest, "a request has a \"type\""),
            Response::error(ErrorCode::UnknownCommand, "unknown command \"nope\""),
            Response::error(ErrorCode::HandshakeRequired, "send hello first"),
            Response::error(ErrorCode::LineTooLong, "the line is too long"),
            Response::error(ErrorCode::SignInFailed, "no account was added"),
            Response::error(
                ErrorCode::VersionMismatch {
                    daemon_protocol: 1,
                    client_protocol: 2,
                    active_tasks: 0,
                },
                "the daemon speaks protocol 1, but the client speaks protocol 2",
            ),
        ],
        ..Samples::default()
    }
}

/// `event` as a client that follows the project gets it. Any `seq` will do, also one that
/// another example has.
pub(crate) fn sample_recorded(seq: u64, event: Event) -> Response {
    Response::Event(Box::new(RecordedEvent {
        seq,
        task: TaskId::new(7).unwrap(),
        recorded_at: UNIX_EPOCH + Duration::from_millis(1_700_000_000_000 + seq),
        event,
    }))
}
