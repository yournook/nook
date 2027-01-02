use crate::open_terminal::{BusyTerminal, TerminalOf};
use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};
use crate::task::TaskId;

pub fn all() -> Samples {
    Samples {
        requests: vec![Request::RestartDaemon],
        responses: vec![
            Response::RestartPlanned {
                active_tasks: 2,
                terminals: Vec::new(),
            },
            Response::RestartPlanned {
                active_tasks: 1,
                terminals: vec![BusyTerminal {
                    of: TerminalOf {
                        project: "app".parse().unwrap(),
                        task: TaskId::new(7),
                    },
                    program: "vim".to_owned(),
                }],
            },
        ],
        ..Samples::default()
    }
}
