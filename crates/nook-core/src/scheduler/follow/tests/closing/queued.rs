//! Tests of a closed pull request whose task Nook itself let wait for a slot. It starts only once
//! GitHub has answered that no rule drops the task, and the others do not wait for that.
//! They protect `docs/task-model.md#what-else-holds-a-task-back`.

use std::num::NonZeroUsize;

use super::*;
use crate::behind::Way;
use crate::hold::{Hold, Limits};
use crate::protocol::{Request, Response};
use crate::queue::Reschedule;
use crate::scheduler::fixture::{asked, listed};
use crate::status::TaskReport;
use crate::store::fixture::change;

pub(super) const HELD: &str = "its pull request was closed, and a rule may drop the task";
const REFUSED: &str =
    "its pull request was closed, and Nook could not drop the task, so you decide";

/// Runs until the test has [freed](Fixture::free_the_slot) the only slot, and passes then.
const HOLDS_THE_SLOT: &str = r#". "$home/hold"; echo held > held"#;

impl Fixture {
    /// Task 1, which Nook wants to resume and which waits for the only slot. Task 2 has that. The
    /// pull request of task 1 was closed meanwhile, as Nook has heard.
    pub(super) async fn queued() -> Self {
        let mut fixture = Self::queued_from(None).await;
        fixture.close_on_github().await;
        fixture
    }

    /// The same, made from `issue` if there is one, and before the pull request is closed.
    async fn queued_from(issue: Option<Issue>) -> Self {
        let fixture = Self::one_slot_with_pull_request(issue).await;
        fixture.stops_at_limit(1).await;
        fixture.take_the_slot().await;
        fixture.start_as(1, fixture.planned(1)).await;
        assert_eq!(fixture.task().state, TaskState::Queued);
        fixture
    }

    /// With one slot, which nobody has, and task 1, made from `issue` if there is one, in pull
    /// request 1.
    pub(super) async fn one_slot_with_pull_request(issue: Option<Issue>) -> Self {
        let begins = ["one_slot_with_pull_request", &format!("{issue:?}")];
        let begin = async move || {
            let fixture = Self::with_one_slot("");
            if let Some(issue) = issue {
                fixture.passes_from(issue, 1).await;
            } else {
                let task = fixture.run("echo mine > code").await;
                fixture.push(task.id).await;
            }
            fixture
        };
        let fixture = Self::copied(&begins, begin).await;
        fixture.write_hold();
        fixture
    }

    async fn request_task(&self, script: &str) -> TaskId {
        let new = NewTask::new(project(), Work::Prompt(script.to_owned()));
        self.scheduler.request(new).await.unwrap().id
    }

    pub(super) async fn take_the_slot(&self) {
        assert_eq!(self.request_task(HOLDS_THE_SLOT).await, id(2));
        // While its worktree is made, no other one can be removed.
        self.until_the_other_is(TaskState::Running).await;
    }

    /// Ends task 2, and lets start what can.
    pub(super) async fn free_the_slot(&self) {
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
        let next = listed(&self.scheduler, &project()).await.1;
        let next = next.expect("a task waits");
        (next.task, next.reason)
    }

    /// Task 1 as a client hears of it that asks for all tasks.
    async fn in_the_list(&self) -> TaskReport {
        let mut tasks = listed(&self.scheduler, &project()).await.0.into_iter();
        tasks.find(|task| task.id == id(1)).unwrap()
    }

    /// Checks that task 1 waits because of `why`, although a slot is free, and that each place that
    /// names a reason says so.
    pub(super) async fn assert_held(&self, why: &str) {
        self.start_what_can().await;
        assert_eq!(self.task().state, TaskState::Queued);
        self.assert_says(why).await;
    }

    async fn assert_says(&self, why: &str) {
        assert_eq!(self.next().await, (id(1), why.to_owned()));
        let told = self.in_the_list().await;
        assert_eq!(told.reason, format!("waiting because {why}"));
    }

    /// Checks that task 1, whose drop was refused, is not the next one, and that its reason says
    /// why.
    async fn assert_never_starts(&self) {
        let state = self.task().state;
        self.start_what_can().await;
        assert_eq!(self.task().state, state);
        assert_eq!(listed(&self.scheduler, &project()).await.1, None);
        let told = self.in_the_list().await;
        assert_eq!(told.reason, format!("waiting because {REFUSED}"));
        assert_eq!(told.turn.as_ref().unwrap().place, None);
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

/// Somebody can add the label at any time until it starts, so the answer changes nothing about what
/// is said.
#[tokio::test]
async fn an_answer_that_no_rule_asks_for_the_drop_lets_the_task_wait_for_its_slot_only() {
    let mut fixture = Fixture::queued().await;
    let both = format!("the only slot is in use; {HELD}");
    fixture.assert_says(&both).await;
    fixture.round().await;
    fixture.assert_says(&both).await;
    // Without the settings, nobody knows about the slots.
    let settings = NookDir::new(fixture.home.nook_dir()).config_file();
    fs::write(&settings, "nonsense").unwrap();
    let told = fixture.in_the_list().await;
    assert_eq!(told.reason, format!("waiting because {HELD}"));
    let unread = format!("the settings of the project cannot be read; {HELD}");
    assert_eq!(fixture.next().await, (id(1), unread));
    fs::write(&settings, "").unwrap();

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
async fn what_the_machine_lacks_is_told_only_if_that_is_the_reason_and_a_stopped_project_always() {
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
    let both = format!("the project is stopped; {HELD}");
    fixture.assert_says(&both).await;
}

/// `nook task behind` says from the answer what becomes of each task that it changed.
#[tokio::test]
async fn a_task_that_does_not_wait_for_a_dropped_one_anymore_says_what_its_closed_pull_request_means()
 {
    for (is_refused, why) in [(false, HELD), (true, REFUSED)] {
        let mut fixture = Fixture::queued().await;
        fixture.let_wait().await;
        if is_refused {
            // Until then, its worktree is made, and the drop would only be put off.
            fixture.until_the_other_is(TaskState::Running).await;
            git(&fixture.task().worktree, &["worktree", "lock", "."]);
            fixture.assert_refused("it is locked").await;
        }
        fixture.scheduler.stop(&project(), id(2)).await.unwrap();
        let dropped = fixture.scheduler.drop_task(project(), id(2), None);
        dropped.await.unwrap();
        let plan = async |way, seen| {
            let (project, task) = (project(), id(2));
            let plan = Request::PlanBehind {
                project,
                task,
                way,
                seen,
            };
            asked(&fixture.scheduler, plan).await
        };
        let Response::Behind { behind, .. } = plan(None, None).await else {
            panic!("nothing waits");
        };
        let changed = plan(Some(Way::DoNotWait), Some(behind)).await;
        let Response::BehindChanged { tasks } = changed else {
            panic!("the way was not taken: {changed:?}");
        };
        let said: Vec<_> = tasks
            .iter()
            .map(|it| (it.id, it.state, &*it.reason))
            .collect();
        let reason = format!("waiting because {why}");
        assert_eq!(said, [(id(1), TaskState::Queued, &*reason)]);
    }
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
        fixture.assert_never_starts().await;
        let task = fixture.task();
        let needs = format!("{:?}", task.needs_from_person());
        assert!(needs.contains("Closed"), "{needs}");
    }

    git(&worktree, &["worktree", "unlock", "."]);
    let scheduler = &fixture.scheduler;
    scheduler.drop_task(project(), id(1), None).await.unwrap();
    assert_eq!(fixture.task().state, TaskState::Dropped);
}

/// Who gives up a task.
#[derive(Debug, Clone, Copy, PartialEq)]
enum By {
    Rule,
    Drop,
    Clean,
}

impl Fixture {
    /// Lets task 1 wait for task 2.
    async fn let_wait(&self) {
        let change = Reschedule {
            after: vec![id(2)],
            ..Reschedule::default()
        };
        let changed = self.scheduler.change_task(project(), id(1), change);
        changed.await.unwrap();
    }

    /// Gives task 1 up, and lets `meanwhile` move task 2 during the teardown, which moves task 1
    /// from `from` to `to`.
    async fn give_up(&self, by: By, [from, to]: [TaskState; 2], meanwhile: [TaskState; 2]) {
        let other = self.store().task(id(2)).unwrap();
        assert_eq!(self.task().state, from, "{}: {}", other.state, other.reason);
        let (tears, torn) = (
            self.home.path().join("tears"),
            self.home.path().join("torn"),
        );
        let mut store = self.store();
        let move_the_other = spawn_blocking(move || {
            wait_until(LONG, || fs::metadata(&tears));
            let [was, is] = meanwhile;
            store.change_state(id(2), change(was, is, "test")).unwrap();
            let state = store.task(id(1)).unwrap().state;
            // Also if that is not what the test wants, or the teardown would never end.
            fs::write(torn, "").unwrap();
            state
        });
        match by {
            By::Rule => self.drop_by_the_label().await,
            By::Drop => {
                let dropped = self.scheduler.drop_task(project(), id(1), None);
                dropped.await.unwrap();
            }
            By::Clean => {
                self.scheduler.clean(project(), id(1)).await.unwrap();
            }
        }
        let ran = self.home.path().join("tears").exists();
        assert!(ran, "{by:?} {from}: {}", self.put_off().await);
        assert_eq!(move_the_other.await.unwrap(), to);
    }

    pub(super) async fn until_the_other_is(&self, state: TaskState) {
        let store = self.store();
        let is_there = move || {
            wait_until(LONG, || {
                let task = store.task(id(2)).unwrap();
                (task.state == state).then_some(()).ok_or(task.state)
            });
        };
        spawn_blocking(is_there).await.unwrap();
    }
}

// The states Waiting and Queued come from other tasks, which end whenever they want.

#[tokio::test]
async fn a_rule_drops_a_task_that_another_one_moves_in_the_queue_during_the_teardown() {
    assert_given_up_although_it_moves(By::Rule).await;
}

#[tokio::test]
async fn a_person_drops_a_task_that_another_one_moves_in_the_queue_during_the_teardown() {
    assert_given_up_although_it_moves(By::Drop).await;
}

#[tokio::test]
async fn a_person_cleans_a_task_that_another_one_moves_in_the_queue_during_the_teardown() {
    assert_given_up_although_it_moves(By::Clean).await;
}

async fn assert_given_up_although_it_moves(by: By) {
    use TaskState::{Cleaned, Dropped, Passed, Queued, Running, Waiting};
    for [from, to] in [[Waiting, Queued], [Queued, Waiting]] {
        let fixture = Fixture::queued().await;
        let meanwhile = if from == Waiting {
            fixture.until_the_other_is(Running).await;
            [Running, Passed]
        } else {
            fixture.free_the_slot().await;
            // Somebody lets the agent do it again.
            [Passed, Running]
        };
        fixture.let_wait().await;
        let torn = wait_until_exists("\"HOME/torn\"");
        fixture.set_teardown(&format!("touch HOME/tears; {torn}"));
        fixture.label();
        // Only a drop keeps what was not committed.
        if by != By::Clean {
            fixture.leave_something();
        }
        fixture.give_up(by, [from, to], meanwhile).await;

        let task = fixture.task();
        let expected = if by == By::Clean { Cleaned } else { Dropped };
        assert_eq!(task.state, expected, "{by:?} {from}: {}", task.reason);
        assert_eq!(task.previous_state, Some(to));
        assert!(!task.worktree.exists());
        if by != By::Clean {
            let left = fixture.repo.git(&["show", "nook/1:left"]);
            assert_eq!(left, "not committed");
        }
        let dropped = format!("dropped by a rule: {BY_LABEL}");
        let rules: &[String] = if by == By::Rule { &[dropped] } else { &[] };
        assert_eq!(fixture.rules().await, rules, "{by:?} {from}");
        assert_eq!(fixture.put_off().await, "");
        // The slot is not needed anymore, whoever has it.
        fs::write(fixture.home.path().join("go"), "").unwrap();
    }
}

#[tokio::test]
async fn a_task_that_waits_for_another_one_says_too_that_a_rule_may_drop_it() {
    let mut fixture = Fixture::queued().await;
    fixture.until_the_other_is(TaskState::Running).await;
    fixture.let_wait().await;
    assert_eq!(fixture.task().state, TaskState::Waiting);
    let both = format!("waits for task 2 (running); {HELD}");
    for has_answered in [false, true] {
        if has_answered {
            // GitHub answers that no rule asks for the drop.
            fixture.round().await;
        }
        // What it waits for is in fields of its own there.
        let told = fixture.in_the_list().await;
        assert_eq!(told.reason, format!("waiting because {HELD}"));
        assert_eq!(fixture.next().await, (id(1), both.clone()));
    }

    // The drop is refused, and then it is not the next one, whatever becomes of task 2.
    git(&fixture.task().worktree, &["worktree", "lock", "."]);
    fixture.assert_refused("it is locked").await;
    assert_eq!(fixture.task().state, TaskState::Waiting);
    fixture.assert_never_starts().await;
    fixture.free_the_slot().await;
    assert_eq!(fixture.task().state, TaskState::Queued);
    fixture.assert_never_starts().await;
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
