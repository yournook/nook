//! Tests of a task whose pull request was closed without a merge: nothing of it starts by itself
//! until a person has decided, or until the pull request is open again.
//! They protect `docs/task-model.md#what-else-holds-a-task-back` and
//! `docs/terminal-ui/usage.md#a-task-that-waits-for-its-limit`.

use super::*;
use crate::records::next_start::{NextStart, StartReason};
use crate::records::queue::Reschedule;
use crate::records::status::TaskReport;
use crate::records::store::fixture::change;
use crate::records::task::event::samples::sample_limit;
use crate::service::cause::CauseKind;
use crate::service::scheduler::fixture::listed;

const YOU_DECIDE: &str = "waiting because its pull request was closed, so you decide";

/// A change that the agent of a further run makes.
const AGAIN: &str = "echo ours > code";

/// Runs until the test has [freed](Fixture::free_the_slot) the only slot, and passes then.
const HOLDS_THE_SLOT: &str = r#". "$home/hold"; echo held > held"#;

impl Fixture {
    /// Task 1, whose pull request 1 was closed, as Nook has heard.
    pub(super) async fn closed() -> Self {
        let mut fixture = Self::with_pull_request("echo mine > code").await;
        fixture.close_on_github().await;
        fixture
    }

    /// Task 1, which Nook wants to resume and which waits for the only slot. Task 2 has that. The
    /// pull request of task 1 was closed meanwhile, as Nook has heard.
    async fn queued() -> Self {
        let begin = async || {
            let fixture = Self::with_one_slot("");
            let task = fixture.run("echo mine > code").await;
            fixture.push(task.id).await;
            fixture
        };
        let mut fixture = Self::copied(&["one_slot_with_pull_request"], begin).await;
        fixture.write_hold();
        fixture.stops_at_limit().await;
        fixture.take_the_slot().await;
        fixture.start_as(fixture.planned()).await;
        assert_eq!(fixture.task().state, TaskState::Queued);
        fixture.close_on_github().await;
        fixture
    }

    /// Waits until the run of task `number` that has ended has let go of everything.
    pub(super) async fn until_over(&self, number: u64) {
        let over = move |this: &Scheduler| this.wait_until_over(&project(), id(number));
        self.scheduler.blocking(over).await.unwrap();
    }

    async fn close_on_github(&mut self) {
        self.until_over(1).await;
        self.github.close(1);
        self.round().await;
        assert!(self.task().closed_undecided);
    }

    /// Lets the agent do task 1 again, as a person who confirmed that. It can have to wait.
    async fn do_it_again(&self) {
        let plan = self.scheduler.plan_fix(project(), id(1), 0).await.unwrap();
        let (script, scheduler) = (AGAIN.to_owned(), &self.scheduler);
        let fix = scheduler.fix(project(), id(1), plan.faults(), script, 0, None);
        fix.await.unwrap();
    }

    /// Another daemon, which knows only what was recorded.
    fn start_another_daemon(&mut self) {
        self.memory = Some(Memory::default());
        self.scheduler = Scheduler::new(
            NookDir::new(self.home.nook_dir()),
            Arc::new(Supervisor::new()),
            self.scheduler.0.environment.clone(),
        );
    }

    /// The agent of task 1, which has passed, ran again and stopped at a limit that is over by now.
    async fn stops_at_limit(&self) {
        self.until_over(1).await;
        let stop = change(TaskState::Running, TaskState::Error, "usage limit");
        let stop = stop.with_usage_limit(Some(sample_limit()));
        let mut store = self.store();
        let runs = change(TaskState::Passed, TaskState::Running, "it runs again");
        store.change_state(id(1), runs).unwrap();
        store
            .change_state(id(1), stop.waiting_for_limit(true))
            .unwrap();
        assert_eq!(self.planned().why, StartReason::LimitOver);
    }

    fn planned(&self) -> NextStart {
        self.task().next_start().unwrap()
    }

    /// Starts task 1 as `planned`, as the daemon does once that is due.
    async fn start_as(&self, planned: NextStart) {
        let scheduler = self.scheduler.clone();
        // Long after the time at which it was planned.
        let now = SystemTime::now() + Duration::from_hours(24);
        let start = move || scheduler.start_planned(&project(), id(1), planned, now);
        spawn_blocking(start).await.unwrap();
    }

    async fn request_task(&self, script: &str) -> TaskId {
        let new = NewTask::new(project(), Work::Prompt(script.to_owned()));
        self.scheduler.request(new).await.unwrap().id
    }

    async fn take_the_slot(&self) {
        assert_eq!(self.request_task(HOLDS_THE_SLOT).await, id(2));
        // While its worktree is made, no other one can be removed.
        self.until_the_other_is(TaskState::Running).await;
    }

    async fn until_the_other_is(&self, state: TaskState) {
        let store = self.store();
        let is_there = move || {
            wait_until(LONG, || {
                let task = store.task(id(2)).unwrap();
                (task.state == state).then_some(()).ok_or(task.state)
            });
        };
        spawn_blocking(is_there).await.unwrap();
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

    /// Task 1 as a client hears of it that asks for all tasks.
    async fn in_the_list(&self) -> TaskReport {
        let mut tasks = listed(&self.scheduler, &project()).await.0.into_iter();
        tasks.find(|task| task.id == id(1)).unwrap()
    }

    /// Checks that task 1 does not start although it could, that it is not the next one, and that it
    /// needs a person and says why.
    async fn assert_left(&self) {
        let state = self.task().state;
        self.start_what_can().await;
        let task = self.task();
        assert_eq!(task.state, state);
        assert!(task.needs_person());
        let causes: Vec<_> = task.causes().iter().map(|cause| cause.kind).collect();
        assert_eq!(causes, [CauseKind::PullRequestClosed]);
        let next = listed(&self.scheduler, &project()).await.1;
        assert!(next.is_none_or(|next| next.task != id(1)));
        let told = self.in_the_list().await;
        assert_eq!(told.reason, YOU_DECIDE);
        assert_eq!(told.turn.as_ref().unwrap().place, None);
    }

    /// Lets task 1 wait for task 2.
    async fn let_wait(&self) {
        let change = Reschedule {
            after: vec![id(2)],
            ..Reschedule::default()
        };
        let changed = self.scheduler.change_task(project(), id(1), change);
        changed.await.unwrap();
    }

    /// Checks that task 1 has started, and waits for its end.
    async fn assert_ran(&self, runs: u32) {
        // To wait for a task that nobody starts would never end.
        let started = self.task();
        assert_eq!(started.runs, runs, "{}", started.reason);
        assert_ne!(started.state, TaskState::Queued, "{}", started.reason);
        self.scheduler.wait(&project(), id(1)).await.unwrap();
        self.until_over(1).await;
    }
}

#[tokio::test]
async fn a_task_that_nook_queued_never_starts_after_the_close_and_a_person_can_drop_it() {
    let mut fixture = Fixture::queued().await;
    fixture.free_the_slot().await;
    for is_new in [false, true] {
        if is_new {
            fixture.start_another_daemon();
        }
        fixture.assert_left().await;
        let events = fixture.events();
        fixture.round().await;
        fixture.assert_left().await;
        assert_eq!(fixture.events(), events);
    }

    let scheduler = &fixture.scheduler;
    scheduler.drop_task(project(), id(1), None).await.unwrap();
    assert_eq!(fixture.task().state, TaskState::Dropped);
}

#[tokio::test]
async fn a_task_that_nook_queued_goes_on_if_its_pull_request_is_open_again() {
    let mut fixture = Fixture::queued().await;
    fixture.free_the_slot().await;
    fixture.assert_left().await;
    let runs = fixture.task().runs;

    fixture.github.reopen(1);
    // The round itself starts it.
    fixture.round().await;

    fixture.assert_ran(runs).await;
}

#[tokio::test]
async fn a_queued_task_whose_pull_request_was_closed_keeps_no_other_one_from_starting() {
    let fixture = Fixture::queued().await;
    let other = fixture.request_task("echo other > code").await;
    // It came later, and it is the one that starts.
    let next = listed(&fixture.scheduler, &project()).await.1.unwrap();
    assert_eq!(next.task, other);

    fixture.free_the_slot().await;
    let started = fixture.store().task(other).unwrap();
    assert_ne!(started.state, TaskState::Queued, "{}", started.reason);
    let ended = fixture.scheduler.wait(&project(), other).await.unwrap();
    assert_eq!(ended.state, TaskState::Passed, "{}", ended.reason);
    fixture.until_over(3).await;
    fixture.assert_left().await;
}

#[tokio::test]
async fn a_task_that_waits_for_another_one_is_left_too_whatever_becomes_of_that_one() {
    let fixture = Fixture::queued().await;
    fixture.let_wait().await;
    assert_eq!(fixture.task().state, TaskState::Waiting);
    fixture.assert_left().await;
    fixture.free_the_slot().await;
    assert_eq!(fixture.task().state, TaskState::Queued);
    fixture.assert_left().await;
}

/// They decided after the close, so nothing asks them again.
#[tokio::test]
async fn a_task_that_a_person_queued_after_the_close_starts() {
    let mut fixture = Fixture::with_one_slot("");
    let task = fixture.run("echo mine > code").await;
    fixture.push(task.id).await;
    fixture.write_hold();
    fixture.take_the_slot().await;
    fixture.close_on_github().await;
    fixture.do_it_again().await;
    assert_eq!(fixture.task().state, TaskState::Queued);

    // GitHub still says that it is closed.
    fixture.round().await;
    assert_eq!(fixture.task().state, TaskState::Queued);
    assert!(!fixture.task().closed_undecided);
    fixture.free_the_slot().await;

    fixture.assert_ran(2).await;
    assert_eq!(fixture.task().state, TaskState::Passed);
}

#[tokio::test]
async fn a_task_at_its_limit_is_resumed_only_after_its_pull_request_is_open_again() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.stops_at_limit().await;
    let planned = fixture.planned();
    fixture.close_on_github().await;
    let (runs, events) = (fixture.task().runs, fixture.events());
    for is_new in [false, true] {
        if is_new {
            fixture.start_another_daemon();
        }
        assert_eq!(fixture.task().next_start(), None);
        fixture.start_as(planned).await;
        assert_eq!(fixture.task().state, TaskState::Error);
        assert_eq!(fixture.events(), events);
    }

    fixture.github.reopen(1);
    fixture.round().await;
    assert_eq!(fixture.planned(), planned);
    fixture.start_as(planned).await;
    fixture.assert_ran(runs + 1).await;
}

/// One daemon does all of it, see [`one_daemon`].
#[tokio::test]
async fn a_planned_retry_starts_only_after_the_pull_request_is_open_again() {
    let mut fixture = Fixture::new();
    let settings = fs::read_to_string(fixture.repo.path().join("nook.toml")).unwrap();
    let retries = "[retry]\nmax = 2\nwait = \"1h\"\non = [\"agent\"]\n";
    fixture.repo.write_nook_toml(&(settings + retries));
    fixture.repo.commit("Nook retries");
    let task = fixture.run("echo mine > code").await;
    fixture.push(task.id).await;
    fixture.github.set_checks(1, &[("test", Some("FAILURE"))]);
    let scheduler = fixture.scheduler.clone();
    let faults = scheduler.plan_fix(project(), id(1), 0).await;
    let faults = faults.unwrap().faults();
    let fix = scheduler.fix(project(), id(1), faults, "exit 3".to_owned(), 0, None);
    fix.await.unwrap();
    let failed = scheduler.wait(&project(), id(1)).await.unwrap();
    let planned = failed.next_start().unwrap();

    fixture.close_on_github().await;
    let (runs, events) = (fixture.task().runs, fixture.events());
    assert_eq!(fixture.task().next_start(), None);
    fixture.start_as(planned).await;
    assert_eq!(fixture.events(), events);

    fixture.github.reopen(1);
    fixture.round().await;
    fixture.start_as(planned).await;
    fixture.assert_ran(runs + 1).await;
}

#[tokio::test]
async fn nothing_happens_to_a_closed_task_and_one_that_was_opened_again_is_followed_as_before() {
    let mut fixture = Fixture::closed().await;
    let events = fixture.events();
    for _ in 0..2 {
        fixture.round().await;
        assert_eq!(fixture.events(), events);
        assert_eq!(fixture.problems(), ["was closed without a merge"]);
    }
    // Nook asks less often if GitHub does not answer, also if it asks only about a closed one.
    fixture.github.fail(Some("gh: Bad Gateway (HTTP 502)"));
    fixture.round().await;
    let pace = &fixture.memory.as_ref().unwrap().paces[&project()];
    assert_eq!((pace.failures, pace.pause), (1, 1));
    fixture.github.fail(None);
    fixture.round().await;

    fixture.github.reopen(1);
    fixture.github.set_checks(1, &[("test", Some("FAILURE"))]);
    fixture.round().await;
    assert_eq!(fixture.problems(), ["CI failed: test"]);
    fixture.close_on_github().await;
    assert_eq!(fixture.problems(), ["was closed without a merge"]);
}

#[tokio::test]
async fn a_person_who_let_the_agent_do_it_again_has_decided() {
    let mut fixture = Fixture::closed().await;
    fixture.do_it_again().await;
    fixture.assert_ran(2).await;

    // Nobody asks about it any more.
    let (events, requests) = (fixture.events(), fixture.github.requests().len());
    fixture.round().await;
    assert_eq!(fixture.events(), events);
    assert_eq!(fixture.github.requests().len(), requests);
}

#[tokio::test]
async fn what_is_wrong_with_a_closed_pull_request_never_affects_an_open_one() {
    let mut fixture = Fixture::closed().await;
    fixture.run("echo other > code").await;
    fixture.push(id(2)).await;
    fixture.round().await;
    let checks = |fixture: &Fixture| {
        let status = fixture.store().task(id(2)).unwrap().pull_request_status;
        status.unwrap().checks.len()
    };
    fixture.github.break_pull_request(Some(1));
    fixture.github.set_checks(2, &[("build", Some("SUCCESS"))]);
    fixture.round().await;

    assert_eq!(checks(&fixture), 1);
    let open = fixture.store().task(id(2)).unwrap();
    assert_eq!(open.pull_request_unreachable, None);
    assert!(fixture.task().pull_request_unreachable.is_some());
    let pace = &fixture.memory.as_ref().unwrap().paces[&project()];
    assert_eq!((pace.failures, pace.pause), (0, 0));

    // What is wrong with the open one is no reason to know nothing of the closed one either.
    fixture.github.break_pull_request(Some(2));
    fixture.github.reopen(1);
    fixture.round().await;
    assert_eq!(fixture.status().state, PullRequestState::Open);
}

/// Who gives up a task.
#[derive(Debug, Clone, Copy, PartialEq)]
enum By {
    Drop,
    Clean,
}

impl Fixture {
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
            By::Drop => {
                let dropped = self.scheduler.drop_task(project(), id(1), None);
                dropped.await.unwrap();
            }
            By::Clean => {
                self.scheduler.clean(project(), id(1)).await.unwrap();
            }
        }
        assert_eq!(move_the_other.await.unwrap(), to);
    }
}

// The states Waiting and Queued come from other tasks, which end whenever they want.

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
            [Running, Passed]
        } else {
            fixture.free_the_slot().await;
            // Somebody lets the agent do it again.
            [Passed, Running]
        };
        fixture.let_wait().await;
        let torn = wait_until_exists("\"HOME/torn\"");
        fixture.set_teardown(&format!("touch HOME/tears; {torn}"));
        // Only a drop keeps what was not committed.
        if by == By::Drop {
            fixture.leave_something();
        }
        fixture.give_up(by, [from, to], meanwhile).await;

        let task = fixture.task();
        let expected = if by == By::Clean { Cleaned } else { Dropped };
        assert_eq!(task.state, expected, "{by:?} {from}: {}", task.reason);
        assert_eq!(task.previous_state, Some(to));
        assert!(!task.worktree.exists());
        if by == By::Drop {
            let left = fixture.repo.git(&["show", "nook/1:left"]);
            assert_eq!(left, "not committed");
        }
        // The slot is not needed anymore, whoever has it.
        fs::write(fixture.home.path().join("go"), "").unwrap();
    }
}
