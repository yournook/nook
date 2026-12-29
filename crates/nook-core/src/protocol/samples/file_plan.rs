//! The examples of the messages and the event of `file_plan`.

use crate::file_plan::event;
use crate::file_plan::{FieldChange, GivenFile, Key, Step, What};
use crate::protocol::samples::Samples;
use crate::protocol::samples::status::sample_task;
use crate::protocol::{Request, Response};
use crate::scheduler::{Field, Mistake, PlannedTask, RequestedTask};
use crate::task::TaskId;

fn sample_difference() -> Vec<Step> {
    let step = |what, task, name: Option<&str>, fields| Step {
        what,
        task: TaskId::new(task),
        name: name.map(str::to_owned),
        title: "Use the table".to_owned(),
        fields,
    };
    let change = |key, from: Option<&str>, to: Option<&str>| FieldChange {
        key,
        from: from.map(str::to_owned),
        to: to.map(str::to_owned),
    };
    let every_key = vec![
        change(Key::Prompt, None, Some("Use the table")),
        change(Key::Issue, Some("#52"), Some("#53")),
        change(Key::After, Some("\"table\", 5"), None),
        change(Key::Priority, Some("normal"), Some("urgent")),
        change(Key::Agent, Some("plain"), None),
        change(Key::Scope, None, Some("src/**, docs/**")),
        change(Key::Branch, None, Some("feature/x")),
        change(Key::Title, Some("Fix it"), None),
    ];
    let title = || vec![change(Key::Title, None, Some("Fix it"))];
    vec![
        // 0 is no ID.
        step(What::Create, 0, Some("docs"), Vec::new()),
        step(What::Change, 7, Some("api"), every_key),
        step(What::KeepStarted, 5, Some("table"), title()),
        step(What::KeepClosed, 6, Some("ui"), title()),
        step(What::Drop, 8, None, Vec::new()),
    ]
}

pub(crate) fn all() -> Samples {
    let run = |again, seen| Request::RunAll {
        project: "app".parse().unwrap(),
        tasks: vec![PlannedTask {
            prompt: Some("Add the table".to_owned()),
            ..PlannedTask::default()
        }],
        only_check: false,
        file: Some(GivenFile {
            path: "plans/app.toml".to_owned(),
            again,
            is_unclear: again,
            seen,
        }),
    };
    let requested = |is_issue_closed| RequestedTask {
        task: sample_task(),
        title: "Fix \"it\"".to_owned(),
        is_issue_closed,
        lacks_others: false,
    };
    let mut responses = vec![
        Response::FileDiffers {
            difference: sample_difference(),
            closed_issues: vec![53],
        },
        Response::FileApplied {
            created: vec![requested(false)],
            changed: vec![requested(true)],
        },
        Response::FileRefused {
            mistakes: vec![Mistake {
                task: 1,
                field: Field::Prompt,
                message: "the prompt is empty".to_owned(),
            }],
        },
    ];
    responses.extend(event::samples::all());
    Samples {
        requests: vec![run(true, None), run(false, Some(sample_difference()))],
        responses,
        ..Samples::default()
    }
}
