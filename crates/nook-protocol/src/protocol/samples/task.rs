use crate::protocol::samples::Samples;
use crate::protocol::samples::issue::sample_issue;
use crate::protocol::samples::status::sample_task;
use crate::protocol::{Request, Response};
use crate::queue::Priority;
use crate::scheduler::{NewTask, Work};
use crate::task::{TaskId, event};

pub fn all() -> Samples {
    let mut responses = vec![
        Response::Task(Box::new(sample_task())),
        Response::InterruptRequested,
    ];
    responses.extend(event::samples::all());
    Samples {
        requests: vec![
            Request::Run(NewTask {
                project: "app".parse().unwrap(),
                branch: Some("feature/x".to_owned()),
                agent: Some("plain".to_owned()),
                scope: vec!["src/**".parse().unwrap()],
                work: Work::Prompt("fix \"it\"\nnow".to_owned()),
                issue: Some(sample_issue()),
                title: Some("Fix \"it\"".parse().unwrap()),
                after: [5, 6].map(|id| TaskId::new(id).unwrap()).to_vec(),
                priority: Priority::Urgent,
                holds_merge: true,
            }),
            Request::Run(NewTask {
                project: "app".parse().unwrap(),
                branch: Some("feature/x".to_owned()),
                agent: Some("plain".to_owned()),
                scope: vec!["src/**".parse().unwrap()],
                work: Work::Conversation(Some("fix it".to_owned())),
                issue: Some(sample_issue()),
                title: Some("Fix \"it\"".parse().unwrap()),
                after: Vec::new(),
                priority: Priority::Low,
                holds_merge: false,
            }),
            Request::Run(NewTask {
                project: "app".parse().unwrap(),
                branch: None,
                agent: None,
                scope: Vec::new(),
                work: Work::Conversation(None),
                issue: None,
                title: None,
                after: Vec::new(),
                priority: Priority::Normal,
                holds_merge: false,
            }),
            Request::Wait {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            },
            Request::Interrupt {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                run: None,
            },
            Request::StopTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                run: None,
            },
        ],
        responses,
        ..Samples::default()
    }
}
