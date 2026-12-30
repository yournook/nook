//! Tests of the text of an issue that a person has read before a task is made of it.

use nook_test_support::LabeledIssue;

use super::label::{OLD, read};
use super::*;
use crate::records::issue::Issue;
use crate::service::protocol::Response;
use crate::service::scheduler::{Field, Mistake, PlannedTask, RequestedTask};

/// A task from `issue`, which the person has read.
fn from(issue: &Issue) -> PlannedTask {
    PlannedTask {
        issue: Some(issue.number),
        read: Some(issue.clone()),
        ..PlannedTask::default()
    }
}

impl Fixture {
    async fn create(&self, tasks: Vec<PlannedTask>) -> Result<Vec<RequestedTask>, Vec<Mistake>> {
        let scheduler = &self.scheduler;
        let requested = scheduler.request_all(project(), tasks, false, None);
        match requested.await.unwrap() {
            Response::TasksRequested { tasks } => Ok(tasks),
            Response::TasksRefused { mistakes } => Err(mistakes),
            other => panic!("no file was given: {other:?}"),
        }
    }
}

#[tokio::test]
async fn a_text_that_changed_after_the_person_read_it_creates_no_task_at_all() {
    let fixture = Fixture::with_a_full_queue("").await;
    let other = LabeledIssue { number: 8, ..OLD };
    fixture.github.set_labeled_issues(&[OLD, other]);
    let tasks = vec![from(&read(&OLD)), from(&read(&other))];

    for (title, body) in [(OLD.title, "Another text"), ("true Other", OLD.body)] {
        let changed = [(7, OLD.title, OLD.body, &[][..]), (8, title, body, &[])];
        fixture.github.set_issues(&changed);
        let mistake = Mistake {
            task: 1,
            field: Field::Issue,
            message: "the text of issue #8 changed after you read it".to_owned(),
        };
        assert_eq!(fixture.create(tasks.clone()).await, Err(vec![mistake]));
        assert_eq!(fixture.tasks(), Vec::<String>::new());
    }

    let same = [7, 8].map(|number| (number, OLD.title, OLD.body, &[][..]));
    fixture.github.set_issues(&same);
    fixture.create(tasks).await.unwrap();
    let tasks = fixture.store().tasks().unwrap();
    let issues: Vec<_> = tasks.into_iter().filter_map(|task| task.issue).collect();
    assert_eq!(issues, [read(&OLD), read(&other)]);
}
