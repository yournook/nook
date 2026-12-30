//! The examples of the messages for the lead of a project.

use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};
use crate::terminal::TerminalSize;

pub(super) fn all() -> Samples {
    let project = || "app".parse().unwrap();
    Samples {
        requests: vec![
            Request::StartLead { project: project() },
            Request::AttachLead {
                project: project(),
                size: TerminalSize {
                    rows: 40.try_into().unwrap(),
                    cols: 120.try_into().unwrap(),
                },
            },
            Request::ClearLead { project: project() },
        ],
        responses: vec![
            Response::LeadStarted,
            Response::LeadCleared { was_there: true },
        ],
        ..Samples::default()
    }
}
