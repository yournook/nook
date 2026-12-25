//! The examples of the messages of `prompt`.

use crate::prompt::{Expected, NewPrompt, event};
use crate::protocol::Request;
use crate::protocol::samples::Samples;
use crate::task::TaskId;

fn sample_edit(expects: Option<Expected>) -> Request {
    Request::EditPrompt {
        project: "app".parse().unwrap(),
        task: TaskId::new(7).unwrap(),
        new: NewPrompt {
            text: "keep the old name".to_owned(),
            expects,
        },
    }
}

pub(crate) fn all() -> Samples {
    let seen = Some("rename it".to_owned());
    Samples {
        requests: vec![
            sample_edit(None),
            sample_edit(Some(Expected::Unstarted(seen))),
            sample_edit(Some(Expected::Unstarted(None))),
            sample_edit(Some(Expected::AutoRetry)),
        ],
        responses: event::samples::all(),
        ..Samples::default()
    }
}
