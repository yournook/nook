//! The examples of the messages about running the checks of a pull request again.

use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};
use crate::pull_request::{RerunAnswer, rerun};
use crate::task::TaskId;

pub(crate) fn all() -> Samples {
    let mut responses = vec![Response::ChecksRunAgain(RerunAnswer {
        checks: vec!["test".to_owned()],
        elsewhere: vec!["coverage".to_owned()],
        unknown: vec!["Test Results".to_owned()],
        refused: Some("This workflow run is too old (HTTP 403)".to_owned()),
    })];
    responses.extend(rerun::samples::all());
    Samples {
        requests: vec![Request::RerunCi {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
        }],
        responses,
        ..Samples::default()
    }
}
