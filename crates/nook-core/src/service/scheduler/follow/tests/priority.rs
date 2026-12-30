//! Tests of the priority that the labels of an issue give its task.

use nook_test_support::LabeledIssue;

use super::issues::SYNC;
use super::label::{OLD, read};
use super::*;
use crate::records::queue::Priority::{self, Low, Normal, Urgent};
use crate::records::queue::Reschedule;
use crate::service::protocol::{Request, Response};
use crate::service::scheduler::fixture::asked;
use crate::system::room::tests::Fake;

const PLAIN: &[&str] = &["nook"];
const HIGH: &[&str] = &["nook", "priority: high"];
const LOW: &[&str] = &["nook", "priority: low"];

const fn issue(number: u64, labels: &'static [&'static str]) -> LabeledIssue {
    LabeledIssue {
        number,
        labels,
        ..OLD
    }
}

impl Fixture {
    fn priority(&self, number: u64) -> Priority {
        self.store().task(id(number)).unwrap().priority
    }

    fn events_of(&self, number: u64) -> usize {
        self.store().events(id(number)).unwrap().len()
    }

    /// The tasks that wait to start, in that order, as the daemon tells it.
    async fn order(&self) -> Vec<u64> {
        let tasks = self.scheduler.tasks(&project()).await.unwrap().into_iter();
        let mut places: Vec<_> = tasks
            .filter_map(|task| Some((task.turn?.place?, task.id.get())))
            .collect();
        places.sort_unstable();
        places.into_iter().map(|(_, id)| id).collect()
    }

    /// A person changes task `number`.
    async fn change(&self, number: u64, change: Reschedule) {
        let changed = self.scheduler.change_task(project(), id(number), change);
        changed.await.unwrap();
    }

    async fn set_priority(&self, number: u64, priority: Priority) {
        let change = Reschedule {
            priority: Some(priority),
            ..Reschedule::default()
        };
        self.change(number, change).await;
    }
}

#[tokio::test]
async fn a_label_that_is_added_or_removed_changes_the_priority_of_a_task_that_has_not_started() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    let other = issue(8, PLAIN);
    fixture.follow(&[issue(7, PLAIN), other]).await;
    assert_eq!(fixture.tasks(), ["2 queued", "3 queued"]);
    assert_eq!(fixture.order().await, [2, 3]);

    let both: &[&str] = &["priority: low", "nook", "priority: high"];
    for (changed, (labels, priority, order)) in (1..).zip([
        (LOW, Low, [3, 2]),
        (HIGH, Urgent, [2, 3]),
        (PLAIN, Normal, [2, 3]),
        (both, Urgent, [2, 3]),
        (LOW, Low, [3, 2]),
        (&["nook", "Priority: High"], Urgent, [2, 3]),
        (&["nook", "bug"], Normal, [2, 3]),
    ]) {
        let now = LabeledIssue {
            changed,
            ..issue(7, labels)
        };
        fixture.follow(&[now, other]).await;
        assert_eq!(fixture.priority(2), priority, "{labels:?}");
        assert_eq!(fixture.order().await, order, "{labels:?}");
        assert_eq!(fixture.priority(3), Normal, "{labels:?}");

        // What stays the same is not recorded again.
        let events = fixture.events_of(2);
        fixture.follow(&[now, other]).await;
        assert_eq!(fixture.events_of(2), events, "{labels:?}");
    }
    assert_eq!(fixture.tasks(), ["2 queued", "3 queued"]);
}

#[tokio::test]
async fn a_task_that_has_started_keeps_its_priority() {
    let mut fixture = Fixture::holding(SYNC);
    let labels = [PLAIN, HIGH, LOW];
    let issues: Vec<_> = (7..).zip(labels).map(|(at, it)| issue(at, it)).collect();
    fixture.follow(&issues).await;
    let state = |fixture: &Fixture| {
        let tasks = fixture.store().tasks().unwrap().into_iter();
        let of_issue = |task: Task| (task.issue.unwrap().number, task.priority);
        let mut tasks: Vec<_> = tasks.map(of_issue).collect();
        tasks.sort_unstable();
        tasks
    };
    let before = [(7, Normal), (8, Urgent), (9, Low)];
    assert_eq!(state(&fixture), before);
    for task in fixture.store().tasks().unwrap() {
        assert!(task.state.is_active(), "{task:?}");
    }

    let others = [HIGH, PLAIN, PLAIN];
    let issues: Vec<_> = (7..).zip(others).map(|(at, it)| issue(at, it)).collect();
    fixture.follow(&issues).await;
    assert_eq!(state(&fixture), before);
    for number in 1..=3 {
        fixture.finish(number).await;
    }
    fixture.follow(&issues).await;
    assert_eq!(state(&fixture), before);
}

#[tokio::test]
async fn a_priority_that_a_person_set_stays() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    fixture.follow(&[issue(7, HIGH)]).await;
    fixture.follow(&[issue(7, HIGH), issue(8, HIGH)]).await;
    assert_eq!(fixture.tasks(), ["2 queued", "3 queued"]);

    fixture.set_priority(2, Low).await;
    // It is the one of the label already, and from now on that of the person.
    fixture.set_priority(3, Urgent).await;
    fixture.follow(&[issue(7, HIGH), issue(8, HIGH)]).await;
    assert_eq!((fixture.priority(2), fixture.priority(3)), (Low, Urgent));
    fixture.follow(&[issue(7, PLAIN), issue(8, PLAIN)]).await;
    assert_eq!((fixture.priority(2), fixture.priority(3)), (Low, Urgent));

    let events = fixture.events_of(3);
    fixture.set_priority(3, Urgent).await;
    assert_eq!(fixture.events_of(3), events);
}

#[tokio::test]
async fn what_else_a_person_changes_leaves_the_priority_to_the_labels() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    fixture.follow(&[issue(7, PLAIN)]).await;
    let events = fixture.events_of(2);
    fixture.change(2, Reschedule::default()).await;
    assert_eq!(fixture.events_of(2), events);

    let after = Reschedule {
        after: vec![id(1)],
        ..Reschedule::default()
    };
    fixture.change(2, after).await;
    fixture.follow(&[issue(7, HIGH)]).await;
    assert_eq!(fixture.tasks(), ["2 waiting"]);
    assert_eq!(fixture.priority(2), Urgent);
}

#[tokio::test]
async fn the_labels_do_not_matter_for_a_task_that_a_person_started_from_the_issue() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    let mine = issue(7, HIGH);
    let by_hand = NewTask {
        issue: Some(read(&mine)),
        ..NewTask::new(project(), Work::Prompt(read(&mine).text()))
    };
    fixture.scheduler.request(by_hand).await.unwrap();
    fixture.follow(&[mine]).await;
    assert_eq!(fixture.tasks(), ["2 queued"]);
    assert_eq!(fixture.priority(2), Normal);
}

#[tokio::test]
async fn of_new_issues_the_most_urgent_one_gets_the_free_slot() {
    let mut fixture = Fixture::with_one_slot(SYNC);
    let issues = [issue(7, LOW), issue(8, PLAIN), issue(9, HIGH)];
    fixture.follow(&issues).await;

    let tasks = fixture.store().tasks().unwrap();
    let numbers: Vec<_> = { tasks.iter() }
        .map(|task| task.issue.as_ref().unwrap().number)
        .collect();
    assert_eq!(numbers, [9, 8, 7]);
    assert!(tasks[0].state.is_active(), "{:?}", tasks[0]);
    assert_eq!(fixture.tasks()[1..], ["2 queued", "3 queued"]);
}

#[tokio::test]
async fn the_command_does_not_repeat_that_the_disk_was_short() {
    let mut fixture = Fixture::with_one_slot(SYNC);
    let fake = Fake::new();
    fake.says().free = 1_000_000_000;
    let supervisor = fixture.scheduler.supervisor();
    supervisor.room().measure_with(fake.clone());
    fixture.follow(&[issue(7, PLAIN)]).await;
    let reason = fixture.store().task(id(1)).unwrap().reason;
    assert_eq!(reason, "waiting for space on the disk");

    // It cannot start, so it is still queued when the command tells of it.
    let stop = fixture.scheduler.stop_project(project(), None, false);
    stop.await.unwrap();
    fake.says().free = 5_000_000_000;
    fixture.github.set_labeled_issues(&[issue(7, HIGH)]);
    let sync = Request::SyncIssues { project: project() };
    let synced = asked(&fixture.scheduler, sync).await;
    let Response::IssuesSynced { tasks, .. } = synced else {
        panic!("nothing was synced: {synced:?}");
    };
    let told: Vec<_> = { tasks.iter() }
        .map(|task| (task.priority, &*task.reason))
        .collect();
    let because = "waiting because the project is stopped";
    assert_eq!(told, [(Urgent, because)]);
}

#[tokio::test]
async fn nook_toml_says_which_labels_count_and_a_change_of_it_does_too() {
    let settings = format!("{SYNC}urgent_label = \"P0\"\nlow_label = \"P3\"\n");
    let mut fixture = Fixture::with_a_full_queue(&settings).await;
    let first = issue(7, &["nook", "P0", "priority: low"]);
    fixture.follow(&[first]).await;
    let issues = [first, issue(8, &["nook", "P3", "priority: high"])];
    fixture.follow(&issues).await;
    assert_eq!((fixture.priority(2), fixture.priority(3)), (Urgent, Low));

    // `nook issue sync` does the same, and tells which tasks changed.
    fixture.set(SYNC);
    let (_, tasks) = fixture.scheduler.sync_issues(project()).await.unwrap();
    let changed: Vec<_> = { tasks.iter() }
        .map(|task| (task.id, task.priority))
        .collect();
    assert_eq!(changed, [(id(2), Low), (id(3), Urgent)]);
}
