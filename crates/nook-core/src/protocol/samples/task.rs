//! The examples of the messages of `task`.

use crate::protocol::samples::Samples;
use crate::protocol::samples::issue::sample_issue;
use crate::protocol::samples::status::sample_task;
use crate::protocol::{Request, Response};
use crate::task::protocol::{Interrupt, Run, RunInteractive, StopTask, Wait};
use crate::task::{TaskId, event};

pub(crate) fn all() -> Samples {
    let mut responses = vec![Response::Task(sample_task()), Response::InterruptRequested];
    responses.extend(event::samples::all());
    Samples {
        requests: vec![
            Request::Run(Run {
                project: "app".parse().unwrap(),
                branch: Some("feature/x".to_owned()),
                agent: Some("plain".to_owned()),
                scope: vec!["src/**".parse().unwrap()],
                prompt: "fix \"it\"\nnow".to_owned(),
                issue: Some(sample_issue()),
                title: Some("Fix \"it\"".parse().unwrap()),
            }),
            Request::RunInteractive(RunInteractive {
                project: "app".parse().unwrap(),
                branch: Some("feature/x".to_owned()),
                agent: Some("plain".to_owned()),
                scope: vec!["src/**".parse().unwrap()],
                prompt: Some("fix it".to_owned()),
                issue: Some(sample_issue()),
                title: Some("Fix \"it\"".parse().unwrap()),
            }),
            Request::RunInteractive(RunInteractive {
                project: "app".parse().unwrap(),
                branch: None,
                agent: None,
                scope: Vec::new(),
                prompt: None,
                issue: None,
                title: None,
            }),
            Request::Wait(Wait {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            }),
            Request::Interrupt(Interrupt {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            }),
            Request::StopTask(StopTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            }),
        ],
        responses,
        ..Samples::default()
    }
}
