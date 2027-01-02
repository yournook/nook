use crate::line_note::{LinePlace, Side, event};
use crate::protocol::Request;
use crate::protocol::samples::Samples;
use crate::task::TaskId;

pub fn all() -> Samples {
    let (project, task) = ("app".parse().unwrap(), TaskId::new(7).unwrap());
    Samples {
        requests: vec![
            Request::NoteLine {
                project: Clone::clone(&project),
                task,
                run: None,
                place: LinePlace {
                    path: "src/lib.rs".to_owned(),
                    line: 12,
                    side: Side::Old,
                },
                text: String::new(),
            },
            Request::SettleNote {
                project,
                task,
                number: 80,
                settled: true,
            },
        ],
        responses: event::samples::all(),
        ..Samples::default()
    }
}
