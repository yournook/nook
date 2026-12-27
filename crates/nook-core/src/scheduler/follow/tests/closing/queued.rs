//! Tests of a closed pull request whose task Nook itself let wait for a slot. It starts only once
//! GitHub has answered that no rule drops the task, and the others do not wait for that.

use std::num::NonZeroUsize;

use super::*;
use crate::hold::{Hold, Limits};

const HELD: &str = "its pull request was closed, and a rule may drop the task";
const REFUSED: &str =
    "its pull request was closed, and Nook could not drop the task, so you decide";

/// Runs until the test has [freed](Fixture::free_the_slot) the only slot.
const HOLDS_THE_SLOT: &str = r#". "$home/hold""#;

impl Fixture {
    /// Task 1, which Nook wants to resume and which waits for the only slot. Task 2 has that. The
    /// pull request of task 1 was closed meanwhile, as Nook has heard.
    async fn queued() -> Self {
        let mut fixture = Self::queued_from(None).await;
        fixture.close_on_github().await;
        fixture
    }

    /// The same, made from `issue` if there is one, and before the pull request is closed.
    async fn queued_from(issue: Option<Issue>) -> Self {
        let fixture = Self::with_one_slot("");
        if let Some(issue) = issue {
            fixture.passes_from(issue, 1).await;
        } else {
            let task = fixture.run("echo mine > code").await;
            fixture.push(task.id).await;
        }
        fixture.stops_at_limit(1).await;
        fixture.take_the_slot().await;
        fixture.start_as(1, fixture.planned(1)).await;
        assert_eq!(fixture.task().state, TaskState::Queued);
        fixture
    }

    async fn request_task(&self, script: &str) -> TaskId {
        let new = NewTask::new(project(), Work::Prompt(script.to_owned()));
        self.scheduler.request(new).await.unwrap().id
    }

    async fn take_the_slot(&self) {
        assert_eq!(self.request_task(HOLDS_THE_SLOT).await, id(2));
    }

    /// Ends task 2, and lets start what can.
    async fn free_the_slot(&self) {
        fs::write(self.home.path().join("go"), "").unwrap();
        self.scheduler.wait(&project(), id(2)).await.unwrap();
        self.until_over(2).await;
        self.start_what_can().await;
    }

    async fn start_what_can(&self) {
        let scheduler = self.scheduler.clone();
        let start = move || scheduler.start_queued_of_now(&project());
        spawn_blocking(start).await.unwrap();
    }

    /// The task that starts next, and why it has not started yet.
    async fn next(&self) -> (TaskId, String) {
        let tasks = self.scheduler.tasks(&project()).await.unwrap();
        let next = self.scheduler.next_of(&project(), &tasks).await.unwrap();
        let next = next.expect("a task waits");
        (next.task, next.reason)
    }

    /// Checks that task 1 waits because of `why`, although a slot is free, and that each place that
    /// names a reason says so.
    async fn assert_held(&self, why: &str) {
        self.start_what_can().await;
        assert_eq!(self.task().state, TaskState::Queued);
        assert_eq!(self.next().await, (id(1), why.to_owned()));
        let tasks = self.scheduler.tasks(&project()).await.unwrap();
        let told = tasks.iter().find(|task| task.id == id(1)).unwrap();
        assert_eq!(told.reason, format!("waiting because {why}"));
    }

    /// Checks that a round lets task 1 run, and that this decides nothing about its pull request.
    async fn assert_starts_after_a_round(&mut self) {
        let runs = self.task().runs;
        self.round().await;
        // The round itself starts it. To wait for a task that nobody starts would never end.
        let started = self.task();
        assert_ne!(started.state, TaskState::Queued, "{}", started.reason);
        let ended = self.scheduler.wait(&project(), id(1)).await.unwrap();
        assert_eq!(ended.runs, runs, "it counts since it was queued");
        self.until_over(1).await;
    }
}

#[tokio::test]
async fn a_task_that_nook_queued_does_not_start_before_the_answer_and_a_rule_drops_it() {
    let mut fixture = Fixture::queued().await;
    fixture.label();
    fixture.free_the_slot().await;
    fixture.assert_held(HELD).await;
    assert!(!fixture.task().needs_person());

    // No answer says nothing about the label.
    fixture.github.fail(Some("no network"));
    fixture.round().await;
    fixture.assert_held(HELD).await;
    fixture.github.fail(None);
    fixture.memory = Some(Memory::default());

    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn a_task_that_nook_queued_starts_once_no_rule_asks_for_its_drop_also_after_a_restart() {
    let mut fixture = Fixture::queued().await;
    fixture.free_the_slot().await;
    fixture.assert_held(HELD).await;
    fixture.start_another_daemon();
    fixture.assert_held(HELD).await;
    fixture.assert_starts_after_a_round().await;
    // It was a start by Nook, so the rule still counts.
    assert!(fixture.task().waits_for_a_rule());
    fixture.label();
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

/// The answer came while the slot was in use, so only the free slot is missing.
#[tokio::test]
async fn an_answer_that_no_rule_asks_for_the_drop_lets_the_task_wait_for_its_slot_only() {
    let mut fixture = Fixture::queued().await;
    assert_eq!(fixture.next().await, (id(1), HELD.to_owned()));
    fixture.round().await;
    let slot = "the only slot is in use".to_owned();
    assert_eq!(fixture.next().await, (id(1), slot));
    fixture.free_the_slot().await;
    assert_ne!(fixture.task().state, TaskState::Queued);
    fixture.scheduler.wait(&project(), id(1)).await.unwrap();
}

/// A login that may not read issues would else block the task for ever.
#[tokio::test]
async fn a_task_that_nook_queued_goes_on_if_only_its_issue_cannot_be_read() {
    let issue = read(&LabeledIssue::new(7));
    let mut fixture = Fixture::queued_from(Some(issue)).await;
    fixture.github.set_labeled_issues(&[LabeledIssue::new(7)]);
    fixture.close_on_github().await;
    fixture.free_the_slot().await;
    fixture.assert_held(HELD).await;
    fixture.github.break_issue_of_task(Some(7));
    fixture.assert_starts_after_a_round().await;
}

#[tokio::test]
async fn a_task_that_nook_queued_goes_on_if_its_pull_request_is_open_again() {
    let mut fixture = Fixture::queued().await;
    fixture.free_the_slot().await;
    fixture.assert_held(HELD).await;
    fixture.github.reopen(1);
    fixture.assert_starts_after_a_round().await;
}

#[tokio::test]
async fn a_task_that_a_rule_may_drop_keeps_no_other_one_from_starting() {
    let fixture = Fixture::queued().await;
    let other = fixture.request_task("echo other > code").await;
    // It came later, and it is the one that starts.
    let slot = "the only slot is in use".to_owned();
    assert_eq!(fixture.next().await, (other, slot));

    fixture.free_the_slot().await;
    let started = fixture.store().task(other).unwrap();
    assert_ne!(started.state, TaskState::Queued, "{}", started.reason);
    let ended = fixture.scheduler.wait(&project(), other).await.unwrap();
    assert_eq!(ended.state, TaskState::Passed, "{}", ended.reason);
    fixture.until_over(3).await;
    fixture.assert_held(HELD).await;

    // A slot is free, so this one starts at once.
    let new = NewTask::new(project(), Work::Prompt("echo new > code".to_owned()));
    let started = fixture.scheduler.request(new).await.unwrap();
    assert_ne!(started.state, TaskState::Queued, "{}", started.reason);
    fixture
        .scheduler
        .wait(&project(), started.id)
        .await
        .unwrap();
}

/// Room on the machine would not let it start, so nothing has to look for that.
#[tokio::test]
async fn what_the_machine_lacks_and_a_stopped_project_are_told_only_if_that_is_the_reason() {
    let fixture = Fixture::queued().await;
    fixture.free_the_slot().await;
    let mut limits = Limits {
        no_room: Some(Hold::Memory),
        ..Limits::new(NonZeroUsize::MIN)
    };
    assert_eq!(fixture.store().no_room(&limits).unwrap(), None);
    limits.no_rule.insert(id(1));
    let short = fixture.store().no_room(&limits).unwrap();
    assert_eq!(short, Some(Hold::Memory));

    let stopped = fixture.scheduler.stop_project(project(), None, false);
    stopped.await.unwrap();
    assert_eq!(fixture.next().await, (id(1), Hold::Stopped.to_string()));
}

/// They decided before the label was there.
#[tokio::test]
async fn a_task_that_a_person_queued_starts_whatever_a_rule_says() {
    let mut fixture = Fixture::with_one_slot("");
    let task = fixture.run("echo mine > code").await;
    fixture.push(task.id).await;
    fixture.take_the_slot().await;
    fixture.close_on_github().await;
    let plan = { &fixture.scheduler }.plan_fix(project(), id(1), 0);
    let faults = plan.await.unwrap().faults.into_iter();
    let faults = faults.map(|report| report.fault).collect();
    let fix = { &fixture.scheduler }.fix(project(), id(1), faults, AGAIN.to_owned(), 0, None);
    fix.await.unwrap();
    assert_eq!(fixture.task().state, TaskState::Queued);

    fixture.label();
    fixture.round().await;
    assert_eq!(fixture.task().state, TaskState::Queued);
    fixture.free_the_slot().await;
    assert_ne!(fixture.task().state, TaskState::Queued);
    let ended = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    assert_eq!((ended.state, ended.runs), (TaskState::Passed, 2));
}

#[tokio::test]
async fn a_queued_task_whose_drop_was_refused_never_starts_and_needs_a_person() {
    let mut fixture = Fixture::queued().await;
    let worktree = fixture.task().worktree;
    git(&worktree, &["worktree", "lock", "."]);
    fixture.free_the_slot().await;
    fixture.assert_refused("it is locked").await;

    for is_new in [false, true] {
        if is_new {
            fixture.start_another_daemon();
            fixture.round().await;
        }
        fixture.assert_held(REFUSED).await;
        let task = fixture.task();
        let needs = format!("{:?}", task.needs_from_person());
        assert!(needs.contains("Closed"), "{needs}");
    }

    git(&worktree, &["worktree", "unlock", "."]);
    let scheduler = &fixture.scheduler;
    scheduler.drop_task(project(), id(1), None).await.unwrap();
    assert_eq!(fixture.task().state, TaskState::Dropped);
}

#[tokio::test]
async fn a_queued_task_does_not_start_while_its_drop_is_put_off() {
    let mut fixture = Fixture::queued().await;
    // This daemon has heard before that no rule asks for it.
    fixture.round().await;
    fixture.label();
    let scheduler = fixture.scheduler.clone();
    let pushing = Pushing::new(&scheduler, &project(), id(1)).unwrap();
    fixture.round().await;
    let put_off = fixture.put_off().await;
    assert!(put_off.contains("the task is being pushed"), "{put_off}");
    fixture.free_the_slot().await;
    fixture.assert_held(HELD).await;

    drop(pushing);
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}
