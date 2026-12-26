//! Tests of the issues that a person looks at before a task is made of each, and of the text
//! that they have read.

use nook_test_support::LabeledIssue;

use super::label::{OLD, read};
use super::*;
use crate::dependency::Blocker;
use crate::issue::Issue;
use crate::issue::plan::PlannedIssue;
use crate::protocol::Response;
use crate::scheduler::{Field, Mistake, PlannedTask, RequestedTask};

const TITLE: &str = "true Fix it";

const fn closed(number: u64, closed_as: &'static str) -> LabeledIssue {
    LabeledIssue {
        is_open: false,
        closed_as,
        ..LabeledIssue::new(number)
    }
}

/// A task from `issue`, which the person has read.
fn from(issue: &Issue) -> PlannedTask {
    PlannedTask {
        issue: Some(issue.number),
        read: Some(issue.clone()),
        ..PlannedTask::default()
    }
}

impl Fixture {
    async fn plan_issues(&self, numbers: &[u64]) -> Result<Vec<PlannedIssue>, crate::Error> {
        self.scheduler
            .plan_issues(project(), numbers.to_vec())
            .await
    }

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
async fn each_issue_comes_with_its_text_its_author_and_what_became_of_its_blockers() {
    let fixture = Fixture::with_a_full_queue("").await;
    let blocked = LabeledIssue {
        title: "Fix the \u{1b}[31mlogin",
        body: "Now.\r\n\r\nDepends on: #14\r\n",
        role: "NONE",
        blocked_by: &[
            ("yournook/app", 8),
            ("yournook/app", 10),
            ("yournook/app", 11),
            ("yournook/app", 12),
            ("yournook/app", 13),
            ("yournook/hidden", 12),
        ],
        ..LabeledIssue::new(7)
    };
    let github = &fixture.github;
    github.set_issues(&[(12, TITLE, "", &[]), (13, TITLE, "", &[])]);
    github.set_labeled_issues(&[
        blocked,
        LabeledIssue::new(8),
        closed(10, "COMPLETED"),
        closed(11, "NOT_PLANNED"),
        LabeledIssue::new(12),
        LabeledIssue::new(13),
    ]);
    // Tasks 2 and 3, of which a person gives up the last one.
    let of_issue = |number| PlannedTask {
        issue: Some(number),
        ..PlannedTask::default()
    };
    fixture
        .create(vec![of_issue(12), of_issue(13)])
        .await
        .unwrap();
    let dropped = fixture.scheduler.drop_task(project(), id(3), None);
    dropped.await.unwrap();

    let plan = fixture.plan_issues(&[8, 7]).await.unwrap();

    let [other, login] = &plan[..] else {
        panic!("there are two: {plan:?}");
    };
    assert_eq!(other.issue, read(&LabeledIssue::new(8)));
    assert!(other.is_by_member);
    assert_eq!(other.blocked_by, []);
    assert_eq!(login.issue.title, "Fix the login");
    assert_eq!(login.issue.body, "Now.\n\nDepends on: #14\n");
    assert_eq!((login.author.as_str(), login.is_by_member), ("mika", false));
    let blockers = login.blocked_by.iter().map(Blocker::to_string);
    let blockers: Vec<_> = blockers.collect();
    let (known, hidden) = blockers.split_at(5);
    assert_eq!(
        known,
        [
            "#8 (open)",
            "#10 (closed)",
            "#11 (closed as not planned)",
            "#12 (task 2)",
            "#13 (open)",
        ]
    );
    // The same number in another repository has nothing to do with task 2.
    assert!(hidden[0].starts_with("yournook/hidden#12 ("), "{hidden:?}");
    assert!(!hidden[0].contains("task"), "{hidden:?}");
    assert_eq!(hidden[1..], ["#14 (GitHub does not show it)"]);
}

#[tokio::test]
async fn an_issue_that_is_not_open_is_named_and_there_is_no_plan() {
    let fixture = Fixture::new();
    let issues = [LabeledIssue::new(7), closed(8, "COMPLETED")];
    fixture.github.set_labeled_issues(&issues);

    for number in [8, 9] {
        let error = fixture.plan_issues(&[7, number]).await.unwrap_err();
        let says = format!("GitHub shows no open issue #{number} in yournook/app");
        assert_eq!(error.to_string(), says);
    }
}

#[tokio::test]
async fn a_text_that_changed_after_the_person_read_it_creates_no_task_at_all() {
    let fixture = Fixture::with_a_full_queue("").await;
    let other = LabeledIssue { number: 8, ..OLD };
    fixture.github.set_labeled_issues(&[OLD, other]);
    let plan = fixture.plan_issues(&[7, 8]).await.unwrap();
    let tasks: Vec<_> = plan.iter().map(|plan| from(&plan.issue)).collect();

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
