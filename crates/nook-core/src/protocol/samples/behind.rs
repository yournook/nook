//! The examples of the messages of `behind`.

use crate::behind::{Behind, Way};
use crate::protocol::samples::Samples;
use crate::protocol::samples::status::sample_task;
use crate::protocol::{Request, Response};
use crate::task::TaskId;

pub(crate) fn all() -> Samples {
    let id = |id| TaskId::new(id).unwrap();
    let behind = Behind {
        direct: vec![id(8), id(9)],
        through: vec![id(11)],
    };
    let plan = |way, seen| Request::PlanBehind {
        project: "app".parse().unwrap(),
        task: id(7),
        way,
        seen,
    };
    let titles = ["Use the table", "Fix \"it\"", "Write the docs"];
    Samples {
        requests: vec![
            plan(None, None),
            plan(Some(Way::DoNotWait), None),
            plan(Some(Way::WaitFor(id(5))), Some(behind.clone())),
            plan(Some(Way::DropAll), Some(behind.clone())),
        ],
        responses: vec![
            Response::Behind {
                behind,
                titles: titles.map(str::to_owned).into(),
            },
            Response::BehindChanged {
                tasks: vec![sample_task()],
            },
        ],
        ..Samples::default()
    }
}
