//! The examples of the messages of `run_all`.

use crate::protocol::samples::Samples;
use crate::protocol::samples::issue::sample_issue;
use crate::protocol::samples::status::sample_task;
use crate::protocol::{Request, Response};
use crate::queue::Priority;
use crate::scheduler::{Field, Mistake, Needed, PlannedTask, RequestedTask};
use crate::task::TaskId;

pub(crate) fn all() -> Samples {
    let mistake = |field, message: &str| Mistake {
        task: 1,
        field,
        message: message.to_owned(),
    };
    Samples {
        requests: vec![Request::RunAll {
            project: "app".parse().unwrap(),
            tasks: vec![
                PlannedTask {
                    prompt: Some("Add the table".to_owned()),
                    ..PlannedTask::default()
                },
                PlannedTask {
                    name: Some("api".to_owned()),
                    prompt: Some("Use the table".to_owned()),
                    issue: Some(52),
                    read: Some(sample_issue()),
                    after: vec![
                        Needed::Name("table".to_owned()),
                        Needed::Task(TaskId::new(5).unwrap()),
                    ],
                    branch: Some("feature/x".to_owned()),
                    agent: Some("plain".to_owned()),
                    scope: vec!["src/**".parse().unwrap()],
                    title: Some("Fix \"it\"".parse().unwrap()),
                    priority: Priority::Urgent,
                },
            ],
            only_check: true,
            file: None,
        }],
        responses: vec![
            Response::TasksRequested {
                tasks: vec![RequestedTask {
                    task: sample_task(),
                    title: "Fix \"it\"".to_owned(),
                    is_issue_closed: true,
                    lacks_others: true,
                }],
            },
            Response::TasksRefused {
                mistakes: vec![
                    mistake(Field::Name, "another task has the name \"api\" already"),
                    mistake(Field::Prompt, "the prompt is empty"),
                    mistake(Field::Issue, "there is no issue #61"),
                    mistake(Field::After(0), "no task has the name \"table\""),
                    mistake(Field::Branch, "the branch is taken"),
                    mistake(Field::Agent, "there is no agent \"plain\""),
                ],
            },
        ],
        ..Samples::default()
    }
}
