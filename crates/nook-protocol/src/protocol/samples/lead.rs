use crate::lead::LeadOf;
use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response, SessionPlace};
use crate::terminal::TerminalSize;

pub fn all() -> Samples {
    let project = || LeadOf::Project("app".parse().unwrap());
    let group = || LeadOf::Group("group-x4f2k9".parse().unwrap());
    let size = TerminalSize {
        rows: 40.try_into().unwrap(),
        cols: 120.try_into().unwrap(),
    };
    Samples {
        requests: vec![
            Request::StartLead { of: project() },
            Request::AttachLead {
                of: project(),
                size,
                place: None,
            },
            Request::ClearLead { of: project() },
            Request::StartLead { of: group() },
            Request::AttachLead {
                of: group(),
                size,
                place: Some(SessionPlace::default()),
            },
            Request::ClearLead { of: group() },
        ],
        responses: vec![
            Response::LeadStarted {
                projects: Vec::new(),
            },
            Response::LeadStarted {
                projects: vec!["app".parse().unwrap(), "api".parse().unwrap()],
            },
            Response::LeadCleared { was_there: true },
        ],
        ..Samples::default()
    }
}
