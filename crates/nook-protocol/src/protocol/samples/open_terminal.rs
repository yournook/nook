use crate::open_terminal::{OpenTerminals, Opened, TerminalOf};
use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};
use crate::task::TaskId;
use crate::terminal::TerminalSize;

pub fn all() -> Samples {
    let of = |task| TerminalOf {
        project: "app".parse().unwrap(),
        task: TaskId::new(task),
    };
    let size = TerminalSize {
        rows: 40.try_into().unwrap(),
        cols: 120.try_into().unwrap(),
    };
    Samples {
        requests: vec![
            Request::OpenTerminal {
                of: of(7),
                device: Some("the key of a phone".to_owned()),
            },
            Request::AttachTerminal { of: of(7), size },
            Request::CloseTerminal { of: of(7) },
            // That of the clone.
            Request::OpenTerminal {
                of: of(0),
                device: None,
            },
            Request::AttachTerminal { of: of(0), size },
            Request::CloseTerminal { of: of(0) },
            Request::CloseTerminalsOfDevices {
                only: Some("the key of a phone".to_owned()),
            },
            Request::CloseTerminalsOfDevices { only: None },
        ],
        responses: vec![
            Response::TerminalOpened(Opened {
                was_open: false,
                agent_works: true,
            }),
            Response::TerminalClosed { was_open: true },
            Response::OpenTerminals(OpenTerminals {
                clone: true,
                tasks: vec![TaskId::new(7).unwrap()],
            }),
        ],
        ..Samples::default()
    }
}
