use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};
use strum::VariantArray as _;

use nook_test_support::TempHome;
use proptest::prelude::*;
use proptest::sample::select;

use super::{LiveTasks, Slots};
use crate::activity::Activity;
use crate::conflicts::{Conflict, FoundConflicts, LookedTask};
use crate::event::{
    AgentNote, CheckOutcome, CheckResult, CheckStarted, CheckWaiting, CommitRecorded, Decider,
    Decision, DiffSummary, Event, FileChange, OtherTask, PullRequest, PushFailed, Retry,
    StateChanged, TaskCreated, Verdict, WaitsFor,
};
use crate::hold::Hold;
use crate::paths::NookDir;
use crate::protocol::{Response, Snapshot, TaskActivity, TaskNotClosed};
use crate::pull_request::closing::samples::queued_and_closed;
use crate::pull_request::{
    Mergeability, PullRequestState, PullRequestStatus, PullRequestUnreachable, Rules,
};
use crate::queue::{Priority, Reschedule};
use crate::retry::auto::samples::will_be_retried;
use crate::retry_stop::RetryStop;
use crate::stop::{Stop, StoppedBy};
use crate::store::EventStore;
use crate::store::fixture::recorded;
use crate::task::{NotClosed, Task, TaskId, TaskState, samples};
use crate::transition::Trigger;

/// What the store is asked to do. A task is named by its position among
/// the tasks, so that every operation makes sense after the ones before.
#[derive(Debug, Clone)]
enum Operation {
    Create(Option<String>),
    /// With whether the user talks to the agent from then on, if the change says so.
    Move {
        task: usize,
        to: TaskState,
        interactive: Option<bool>,
    },
    /// Moves the task as a person does who decides about it.
    Decide {
        task: usize,
    },
    /// Moves the task as the end of a conversation in which nothing happened does.
    GoBack {
        task: usize,
    },
    LeaveNote {
        task: usize,
    },
    StartCheck {
        task: usize,
        number: u32,
    },
    WaitWithCheck {
        task: usize,
        number: u32,
    },
    EndCheck {
        task: usize,
        passes: bool,
    },
    Commit {
        task: usize,
    },
    Diff {
        task: usize,
        files: usize,
    },
    OpenPullRequest {
        task: usize,
        number: u64,
    },
    FailToPush {
        task: usize,
    },
    /// With whether GitHub answers.
    AskAboutPullRequest {
        task: usize,
        answers: bool,
    },
    /// Adds the dependency on another task or takes it away.
    Change {
        task: usize,
        priority: Priority,
        on: usize,
        adds: bool,
    },
}

fn operation() -> impl Strategy<Value = Operation> {
    prop_oneof![
        2 => proptest::option::of("[a-z ]{0,12}").prop_map(Operation::Create),
        4 => (any::<usize>(), select(TaskState::VARIANTS.to_vec()), any::<Option<bool>>())
            .prop_map(|(task, to, interactive)| Operation::Move { task, to, interactive }),
        1 => any::<usize>().prop_map(|task| Operation::Decide { task }),
        1 => any::<usize>().prop_map(|task| Operation::GoBack { task }),
        2 => any::<usize>().prop_map(|task| Operation::LeaveNote { task }),
        2 => (any::<usize>(), 1..4u32)
            .prop_map(|(task, number)| Operation::StartCheck { task, number }),
        2 => (any::<usize>(), 1..4u32)
            .prop_map(|(task, number)| Operation::WaitWithCheck { task, number }),
        2 => (any::<usize>(), any::<bool>())
            .prop_map(|(task, passes)| Operation::EndCheck { task, passes }),
        1 => any::<usize>().prop_map(|task| Operation::Commit { task }),
        1 => (any::<usize>(), 0..2usize)
            .prop_map(|(task, files)| Operation::Diff { task, files }),
        1 => (any::<usize>(), 1..4u64)
            .prop_map(|(task, number)| Operation::OpenPullRequest { task, number }),
        2 => any::<usize>().prop_map(|task| Operation::FailToPush { task }),
        2 => (any::<usize>(), any::<bool>())
            .prop_map(|(task, answers)| Operation::AskAboutPullRequest { task, answers }),
        3 => (
            any::<usize>(),
            select(vec![Priority::Low, Priority::Normal, Priority::Urgent]),
            any::<usize>(),
            any::<bool>(),
        )
            .prop_map(|(task, priority, on, adds)| Operation::Change { task, priority, on, adds }),
    ]
}

fn opened(number: u64) -> PullRequest {
    PullRequest {
        number,
        url: format!("https://github.com/yournook/app/pull/{number}"),
        title: "Fix it".to_owned(),
        commit: "c0ffee".to_owned(),
    }
}

/// Records what GitHub says about the pull request of `task`, or that it does not answer.
fn ask(store: &mut EventStore, task: &Task, answers: bool) {
    let Some(open) = &task.pull_request else {
        return;
    };
    let event = if answers {
        Event::PullRequestObserved(Box::new(PullRequestStatus {
            state: PullRequestState::Open,
            commit: "c0ffee".to_owned(),
            base: "main".into(),
            base_commit: None,
            mergeability: Mergeability::Unknown,
            checks: Vec::new(),
            reviews: Vec::new(),
            comments: Vec::new(),
            has_more: false,
            is_draft: false,
            auto_merge: None,
            rules: Rules::Unknown,
            checks_registered: false,
        }))
    } else {
        Event::PullRequestUnreachable(PullRequestUnreachable {
            last_answer: UNIX_EPOCH,
            detail: "no answer".to_owned(),
        })
    };
    store
        .record_about_pull_request(task.id, open, event)
        .unwrap();
}

fn move_to(store: &mut EventStore, id: TaskId, to: TaskState, interactive: Option<bool>) {
    let from = store.task(id).unwrap().state;
    let change = StateChanged {
        from,
        to,
        reason: format!("{from} to {to}"),
        decision: None,
        retry: interactive.map(|interactive| Retry {
            prompt: None,
            agent: "plain".to_owned(),
            interactive,
            fix: Vec::new(),
        }),
        interrupted: false,
        resumes: false,
        or_anew: false,
        conversation_gone: false,
        agent_in_doubt: false,
        back_from: None,
        more_time: Vec::new(),
        usage_limit: None,
        unused: None,
        failure: None,
        auto_retry: false,
        rule: None,
        limit_step: None,
        run_end: None,
        stopped_by: None,
        branch_unread: false,
    };
    // Moving a closed task back may find its branch taken.
    let _ = store.change_state(id, change);
}

/// Brings the task back to Failed, where it came to from Verifying.
fn go_back(store: &mut EventStore, id: TaskId) {
    let change = StateChanged {
        from: store.task(id).unwrap().state,
        to: TaskState::Failed,
        reason: "a gate failed".to_owned(),
        decision: None,
        retry: None,
        interrupted: false,
        resumes: false,
        or_anew: false,
        conversation_gone: false,
        agent_in_doubt: false,
        back_from: Some(TaskState::Verifying),
        more_time: Vec::new(),
        usage_limit: None,
        unused: None,
        failure: None,
        auto_retry: false,
        rule: None,
        limit_step: None,
        run_end: None,
        stopped_by: None,
        branch_unread: false,
    };
    // As for any other move.
    let _ = store.change_state(id, change);
}

fn leave_note(store: &mut EventStore, id: TaskId) {
    let note = AgentNote {
        text: "look\nhere".to_owned(),
        is_cut: false,
        is_complete: true,
        before_sent_back: false,
    };
    store.record_note(id, note).unwrap();
}

fn decide(store: &mut EventStore, id: TaskId) {
    let change = StateChanged {
        from: store.task(id).unwrap().state,
        to: TaskState::Passed,
        reason: "approved".to_owned(),
        decision: Some(Decision {
            by: Decider::User,
            commit: "c0ffee".to_owned(),
            verdict: Verdict::Approved { reason: None },
        }),
        retry: None,
        interrupted: false,
        resumes: false,
        or_anew: false,
        conversation_gone: false,
        agent_in_doubt: false,
        back_from: None,
        more_time: Vec::new(),
        usage_limit: None,
        unused: None,
        failure: None,
        auto_retry: false,
        rule: None,
        limit_step: None,
        run_end: None,
        stopped_by: None,
        branch_unread: false,
    };
    // As for any other move.
    let _ = store.change_state(id, change);
}

fn fail_to_push(store: &mut EventStore, id: TaskId) {
    let failed = PushFailed {
        commit: "c0ffee".to_owned(),
        detail: "no remote".to_owned(),
        in_update: false,
    };
    store.record_push_failed(id, failed).unwrap();
}

fn waiting(number: u32, project: Option<&str>) -> CheckWaiting {
    CheckWaiting {
        name: format!("check {number}"),
        number,
        total: 3,
        waits_for: WaitsFor::Task(OtherTask {
            project: project.map(|name| name.parse().unwrap()),
            task: TaskId::new(19),
        }),
    }
}

fn end_check(store: &mut EventStore, id: TaskId, passes: bool) {
    let result = CheckResult {
        name: "check".to_owned(),
        on_fail: crate::config::OnFail::Fail,
        outcome: if passes {
            CheckOutcome::Passed
        } else {
            CheckOutcome::Failed
        },
        exit_code: Some(i32::from(!passes)),
        duration: Duration::from_millis(5),
        commit: "c0ffee".to_owned(),
        config_commit: "ba5e".to_owned(),
        env_hash: "e1".to_owned(),
        timeout: Duration::from_secs(60),
        taken_from: None,
        went_on: false,
    };
    store.record_check(id, result).unwrap();
}

/// Creates a task that needs the first one, if there is one.
fn create(store: &mut EventStore, prompt: Option<String>) {
    let first = store.tasks().unwrap().first().map(|task| task.id);
    let created = store.create_task(|id| TaskCreated {
        branch: format!("nook/{id}"),
        worktree: PathBuf::from(format!("/w/{id}")),
        state: TaskState::Queued,
        reason: "waits".to_owned(),
        prompt,
        agent: None,
        scope: Vec::new(),
        interactive: false,
        issue: None,
        title: None,
        by_label: false,
        after: first.into_iter().collect(),
        blocked_by: Vec::new(),
        priority: Priority::Urgent,
        from_file: None,
        reach: None,
        by_lead: None,
    });
    created.unwrap();
}

fn reschedule(store: &mut EventStore, id: TaskId, priority: Priority, on: TaskId, adds: bool) {
    let (after, not_after) = if adds {
        (vec![on], Vec::new())
    } else {
        (Vec::new(), vec![on])
    };
    let change = Reschedule {
        priority: Some(priority),
        after,
        not_after,
        agent: None,
    };
    // It is refused if the task has started, or would wait for itself.
    let _ = store.reschedule(id, &change);
}

fn record_diff(store: &mut EventStore, id: TaskId, files: usize) {
    let file = FileChange {
        path: "a".to_owned(),
        is_new: false,
        added: Some(1),
        deleted: Some(0),
    };
    let summary = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: vec![file; files],
    };
    store.record_diff_summary(id, summary).unwrap();
}

fn run(store: &mut EventStore, operation: &Operation) {
    let tasks = store.tasks().unwrap();
    let pick = |task: usize| tasks.get(task % tasks.len().max(1)).map(|task| task.id);
    match operation {
        Operation::Create(prompt) => create(store, prompt.clone()),
        Operation::Move {
            task,
            to,
            interactive,
        } => {
            if let Some(id) = pick(*task) {
                move_to(store, id, *to, *interactive);
            }
        }
        Operation::Decide { task } => {
            if let Some(id) = pick(*task) {
                decide(store, id);
            }
        }
        Operation::GoBack { task } => {
            if let Some(id) = pick(*task) {
                go_back(store, id);
            }
        }
        Operation::LeaveNote { task } => {
            if let Some(id) = pick(*task) {
                leave_note(store, id);
            }
        }
        Operation::StartCheck { task, number } => {
            if let Some(id) = pick(*task) {
                let started = CheckStarted {
                    name: format!("check {number}"),
                    number: *number,
                    total: 3,
                };
                store.record_check_started(id, started).unwrap();
            }
        }
        Operation::WaitWithCheck { task, number } => {
            if let Some(id) = pick(*task) {
                store
                    .record_check_waiting(id, waiting(*number, None))
                    .unwrap();
            }
        }
        Operation::EndCheck { task, passes } => {
            if let Some(id) = pick(*task) {
                end_check(store, id, *passes);
            }
        }
        Operation::Commit { task } => {
            if let Some(id) = pick(*task) {
                let commit = CommitRecorded {
                    commit: "c0ffee".to_owned(),
                    created: true,
                };
                store.record_commit(id, commit).unwrap();
            }
        }
        Operation::Diff { task, files } => {
            if let Some(id) = pick(*task) {
                record_diff(store, id, *files);
            }
        }
        Operation::OpenPullRequest { task, number } => {
            if let Some(id) = pick(*task) {
                store.record_pull_request(id, opened(*number)).unwrap();
            }
        }
        Operation::FailToPush { task } => {
            if let Some(id) = pick(*task) {
                fail_to_push(store, id);
            }
        }
        Operation::AskAboutPullRequest { task, answers } => {
            let task = tasks.get(task % tasks.len().max(1));
            if let Some(task) = task {
                ask(store, task, *answers);
            }
        }
        Operation::Change {
            task,
            priority,
            on,
            adds,
        } => {
            if let (Some(id), Some(on)) = (pick(*task), pick(*on)) {
                reschedule(store, id, *priority, on, *adds);
            }
        }
    }
}

/// A client that follows the store, over the wire.
struct Client {
    live: LiveTasks,
    after: u64,
}

impl Client {
    fn connect(store: &EventStore) -> Self {
        let snapshot = store.snapshot().unwrap();
        let after = snapshot.seq;
        let mut client = Self {
            live: LiveTasks::default(),
            after,
        };
        client.receive(&Response::Snapshot(snapshot));
        client
    }

    /// Gets what was recorded since it last did, as after a connection that was lost.
    fn catch_up(&mut self, store: &EventStore) {
        for recorded in store.events_after(self.after, usize::MAX >> 1).unwrap() {
            self.after = recorded.seq;
            self.receive(&Response::Event(Box::new(recorded)));
        }
    }

    fn receive(&mut self, message: &Response) {
        let line = serde_json::to_string(message).unwrap();
        self.live.apply(serde_json::from_str(&line).unwrap());
    }

    fn tasks(&self) -> Vec<Task> {
        self.live.tasks().cloned().collect()
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn every_client_ends_with_the_tasks_of_the_store_whenever_it_connects(
        operations in prop::collection::vec(operation(), 0..40),
        lost in any::<prop::sample::Index>(),
        late in any::<prop::sample::Index>(),
    ) {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let project = "app".parse().unwrap();
        let mut store = EventStore::create(&nook,&project).unwrap();
        let lost = lost.index(operations.len() + 1);
        let late = late.index(operations.len() + 1);
        let mut always = Client::connect(&store);
        let mut reconnects = Client::connect(&store);
        let mut connects_late = (late == 0).then(|| Client::connect(&store));
        for (done, operation) in (1..).zip(&operations) {
            run(&mut store, operation);
            always.catch_up(&store);
            if done <= lost {
                reconnects.catch_up(&store);
            }
            if done == late {
                connects_late = Some(Client::connect(&store));
            }
        }
        reconnects.catch_up(&store);
        let mut connects_late = connects_late.expect("it connects after one of them");
        connects_late.catch_up(&store);

        // Another store reads every event again.
        let tasks = EventStore::open(&nook, &project).unwrap().tasks().unwrap();
        prop_assert_eq!(&store.tasks().unwrap(), &tasks);
        prop_assert_eq!(&always.tasks(), &tasks);
        prop_assert_eq!(&reconnects.tasks(), &tasks);
        prop_assert_eq!(&connects_late.tasks(), &tasks);
    }
}

#[test]
fn a_task_has_the_first_line_of_its_note_until_a_person_decides() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let mut store = EventStore::create(&nook, &"app".parse().unwrap()).unwrap();
    let mut live = LiveTasks::default();
    let mut seq = 0;
    let mut note_after = |operation| {
        run(&mut store, &operation);
        for recorded in store.events_after(seq, usize::MAX >> 1).unwrap() {
            seq = recorded.seq;
            live.apply(Response::Event(Box::new(recorded)));
        }
        live.tasks().next().unwrap().note.clone()
    };
    let look = Some("look".to_owned());
    let failed = Operation::Move {
        task: 0,
        to: TaskState::Failed,
        interactive: None,
    };

    assert_eq!(note_after(Operation::Create(None)), None);
    assert_eq!(note_after(Operation::LeaveNote { task: 0 }), look);
    assert_eq!(note_after(failed), look);
    assert_eq!(note_after(Operation::Decide { task: 0 }), None);
}

#[test]
fn an_event_that_starts_a_run_counts_also_if_nothing_happens_in_it() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let mut store = EventStore::create(&nook, &"app".parse().unwrap()).unwrap();
    let mut live = LiveTasks::default();
    let mut seq = 0;
    let mut runs_after = |operation| {
        run(&mut store, &operation);
        for recorded in store.events_after(seq, usize::MAX >> 1).unwrap() {
            seq = recorded.seq;
            live.apply(Response::Event(Box::new(recorded)));
        }
        live.tasks().next().unwrap().runs
    };
    let to = |to| Operation::Move {
        task: 0,
        to,
        interactive: None,
    };

    assert_eq!(runs_after(Operation::Create(None)), 1);
    assert_eq!(runs_after(to(TaskState::Verifying)), 1);
    assert_eq!(runs_after(to(TaskState::Failed)), 1);
    // A retry that waits is a run already, and still the same one when it starts.
    assert_eq!(runs_after(to(TaskState::Queued)), 2);
    assert_eq!(runs_after(to(TaskState::Preparing)), 2);
    assert_eq!(runs_after(to(TaskState::Failed)), 2);
    // A conversation in which nothing happened.
    assert_eq!(runs_after(to(TaskState::Running)), 3);
    assert_eq!(runs_after(Operation::GoBack { task: 0 }), 3);
    assert_eq!(runs_after(to(TaskState::Dropped)), 3);
}

#[test]
fn a_check_that_did_not_pass_counts_until_the_checks_begin_again() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let mut store = EventStore::create(&nook, &"app".parse().unwrap()).unwrap();
    let mut passed_after = |operation| {
        run(&mut store, &operation);
        store.snapshot().unwrap().tasks[0].checks_passed
    };
    let to = |to| Operation::Move {
        task: 0,
        to,
        interactive: None,
    };
    let end = |passes| Operation::EndCheck { task: 0, passes };

    assert_eq!(passed_after(Operation::Create(None)), None);
    assert_eq!(passed_after(to(TaskState::Verifying)), None);
    assert_eq!(passed_after(end(true)), Some(true));
    assert_eq!(passed_after(end(false)), Some(false));
    assert_eq!(passed_after(end(true)), Some(false));
    assert_eq!(passed_after(to(TaskState::NeedsReview)), Some(false));
    assert_eq!(passed_after(Operation::Decide { task: 0 }), Some(false));
    // A conversation in which nothing happened has no checks of its own.
    assert_eq!(passed_after(to(TaskState::Running)), Some(false));
    assert_eq!(passed_after(Operation::GoBack { task: 0 }), Some(false));
    assert_eq!(passed_after(to(TaskState::Verifying)), None);
    assert_eq!(passed_after(end(true)), Some(true));
}

#[test]
fn a_check_waits_until_it_starts_or_the_task_is_in_another_state() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let mut store = EventStore::create(&nook, &"app".parse().unwrap()).unwrap();
    run(&mut store, &Operation::Create(None));
    let mut checks_after = |operation| {
        run(&mut store, &operation);
        let task = store.tasks().unwrap().remove(0);
        let waits = task.waiting_check.map(|waiting| waiting.to_string());
        (waits, task.running_check.map(|running| running.name))
    };
    let wait = |number| Operation::WaitWithCheck { task: 0, number };
    let waits = |number| (Some(format!("check {number} waits for task 19")), None);

    assert_eq!(checks_after(wait(1)), waits(1));
    let start = Operation::StartCheck { task: 0, number: 1 };
    assert_eq!(checks_after(start), (None, Some("check 1".to_owned())));
    let end = Operation::EndCheck {
        task: 0,
        passes: true,
    };
    assert_eq!(checks_after(end), (None, None));
    assert_eq!(checks_after(wait(2)), waits(2));
    let stop = Operation::Move {
        task: 0,
        to: TaskState::Error,
        interactive: None,
    };
    assert_eq!(checks_after(stop), (None, None));

    assert_eq!(
        waiting(1, Some("web")).to_string(),
        "check 1 waits for task 19 of web"
    );
}

#[test]
fn an_activity_holds_until_the_task_or_its_check_goes_on() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let mut store = EventStore::create(&nook, &"app".parse().unwrap()).unwrap();
    let mut live = LiveTasks::default();
    let id = TaskId::new(1).unwrap();
    let mut seq = 0;
    // Whether there is an activity before and after the client is told one.
    let mut after = |operation| {
        run(&mut store, &operation);
        for recorded in store.events_after(seq, usize::MAX >> 1).unwrap() {
            seq = recorded.seq;
            live.apply(Response::Event(Box::new(recorded)));
        }
        let is_told = |live: &LiveTasks| {
            let task = live.task(id).unwrap();
            assert_eq!(task.waits_for_user(), task.activity.is_some());
            task.activity.is_some()
        };
        let before = is_told(&live);
        live.apply(Response::Activity(TaskActivity {
            task: id,
            activity: Activity {
                last_output: None,
                last_operation: None,
                waits_for_user: true,
            },
        }));
        (before, is_told(&live))
    };
    let to = |to| Operation::Move {
        task: 0,
        to,
        interactive: None,
    };
    let start = |number| Operation::StartCheck { task: 0, number };

    assert_eq!(after(Operation::Create(None)), (false, false));
    assert_eq!(after(to(TaskState::Preparing)), (false, false));
    assert_eq!(after(to(TaskState::Running)), (false, true));
    assert_eq!(after(Operation::Commit { task: 0 }), (true, true));
    assert_eq!(after(to(TaskState::Verifying)), (false, false));
    assert_eq!(after(start(1)), (false, true));
    assert_eq!(after(start(2)), (false, true));
    let end = Operation::EndCheck {
        task: 0,
        passes: true,
    };
    assert_eq!(after(end), (false, false));
    assert_eq!(after(to(TaskState::Failed)), (false, false));
}

#[test]
fn slots_are_replaced_and_other_messages_are_ignored() {
    let mut live = LiveTasks::default();
    assert_eq!(live.slots(), None);
    let slots = |used| Slots {
        max_parallel: std::num::NonZeroUsize::new(2),
        used,
    };

    live.apply(Response::Slots(slots(1)));
    live.apply(Response::Slots(slots(2)));
    live.apply(Response::Pong);

    assert_eq!(live.slots(), Some(slots(2)));
    assert_eq!(live.tasks().count(), 0);
}

/// The daemon says that this is over only with its next round.
#[test]
fn a_task_that_went_on_is_not_one_that_cannot_be_closed() {
    let mut live = LiveTasks::default();
    let task = |state_event| Task {
        state_event,
        ..samples::task(TaskState::Passed)
    };
    let why = "a lock".to_owned();
    let not_closed = TaskNotClosed {
        task: task(7).id,
        state_event: 7,
        why: Some(why.clone()),
        by_merge: false,
    };
    let tasks = vec![not_closed];
    live.apply(Response::TasksNotClosed { tasks });
    let mut told = |task: Task| {
        let tasks = vec![task];
        live.apply(Response::Snapshot(Snapshot { seq: 1, tasks }));
        live.tasks().next().unwrap().not_closed.clone()
    };
    assert_eq!(told(task(7)), Some(NotClosed::Fails(why)));
    assert_eq!(told(task(8)), None);
}

/// #644: both tasks of a pair have the conflict until the daemon finds none or one is closed.
#[test]
fn a_task_has_the_conflicts_that_the_daemon_found_last() {
    let id = |id| TaskId::new(id).unwrap();
    let tasks = |second| {
        let tasks = [(1, TaskState::Running), (2, second)];
        let tasks = tasks.map(|(number, state)| Task {
            id: id(number),
            is_uncommitted: true,
            ..samples::task(state)
        });
        Response::Snapshot(Snapshot {
            seq: 1,
            tasks: tasks.into(),
        })
    };
    let looked = |task| LookedTask { task, commit: None };
    let conflict = Conflict {
        task: id(1),
        with: Some(id(2)),
        files: vec!["a".to_owned()],
        more_files: 0,
    };
    let found = |conflicts| {
        Response::Conflicts(FoundConflicts {
            looked_at: Some(UNIX_EPOCH),
            tasks: [1, 2].map(id).map(looked).into(),
            conflicts,
            ..FoundConflicts::default()
        })
    };
    let mut live = LiveTasks::default();
    let mut told = |message| {
        live.apply(message);
        let conflicts = live.tasks().map(|task| task.conflicts.as_ref()?.hint());
        conflicts.collect::<Vec<_>>()
    };
    assert_eq!(told(tasks(TaskState::Running)), [None, None]);
    let both = [2, 1].map(|other| Some(format!("conflicts with {other}")));
    assert_eq!(told(found(vec![conflict.clone()])), both);
    assert_eq!(told(tasks(TaskState::Dropped)), [None, None]);
    assert_eq!(told(tasks(TaskState::Running)), both);
    assert_eq!(told(found(Vec::new())), [None, None]);
}

#[test]
fn a_queued_task_has_what_holds_back_all_of_them_as_the_daemon_said_last() {
    let pending = |id, state, talks| Task {
        id: TaskId::new(id).unwrap(),
        talks,
        ..samples::task(state)
    };
    let mut live = LiveTasks::default();
    live.apply(Response::Snapshot(Snapshot {
        seq: 1,
        tasks: vec![
            pending(1, TaskState::Queued, false),
            pending(2, TaskState::Waiting, false),
            // A conversation needs no slot.
            pending(3, TaskState::Queued, true),
        ],
    }));
    let mut holds = |message| {
        live.apply(message);
        let holds = live.tasks().map(|task| task.queue_hold.as_deref().cloned());
        let [first, waits, talks] = holds.collect::<Vec<_>>().try_into().unwrap();
        assert_eq!((waits, talks), (None, None));
        first
    };
    let slots = |max_parallel, used| {
        Response::Slots(Slots {
            max_parallel: NonZeroUsize::new(max_parallel),
            used,
        })
    };
    let full = Hold::Slots {
        limit: NonZeroUsize::new(2).unwrap(),
    };
    let stop = Stop {
        by: StoppedBy::User,
        reason: None,
        at: UNIX_EPOCH,
    };

    assert_eq!(holds(Response::Pong), None);
    assert_eq!(holds(slots(2, 1)), None);
    assert_eq!(holds(slots(2, 2)), Some(full.clone()));
    // The limit can be lowered while they run.
    assert_eq!(holds(slots(2, 3)), Some(full.clone()));
    let stopped = Response::ProjectStop { stop: Some(stop) };
    assert_eq!(holds(stopped), Some(Hold::Stopped));
    assert_eq!(holds(Response::ProjectStop { stop: None }), Some(full));
    // The settings cannot be read, so nobody knows how many there are.
    assert_eq!(holds(slots(0, 3)), None);
}

#[test]
fn a_task_that_nook_would_retry_says_that_the_retries_are_stopped_whatever_else_holds_it() {
    let failed = will_be_retried();
    let with = |id, trigger| {
        let events = [StateChanged::new(failed.state, trigger, "again".to_owned()).unwrap()];
        let events = recorded(events.map(Event::StateChanged));
        let task = { events.iter() }.fold(Some(failed.clone()), Task::after);
        Task {
            id: TaskId::new(id).unwrap(),
            ..task.unwrap()
        }
    };
    let mut live = LiveTasks::default();
    live.apply(Response::Snapshot(Snapshot {
        seq: 1,
        tasks: vec![
            failed.clone(),
            with(2, Trigger::AutoRetryAtLimit),
            with(3, Trigger::RetryAtLimit),
        ],
    }));
    live.apply(Response::NoRoom {
        no_room: Some(Hold::Memory.no_room()),
    });
    let stop = RetryStop {
        task: failed.id,
        at: UNIX_EPOCH,
    };
    let project = Stop {
        by: StoppedBy::User,
        reason: None,
        at: UNIX_EPOCH,
    };
    let holds = |live: &LiveTasks| -> Vec<_> {
        let of = |task: &Task| (task.queue_hold.as_deref().cloned(), task.no_room.is_some());
        live.tasks().map(of).collect()
    };
    assert_eq!(live.retry_stop(), None);
    assert_eq!(holds(&live), [(None, false), (None, true), (None, true)]);

    live.apply(Response::RetryStop { stop: Some(stop) });
    assert_eq!(live.retry_stop(), Some(stop));
    let held = || (Some(Hold::Retries), false);
    assert_eq!(holds(&live), [held(), held(), (None, true)]);
    live.apply(Response::ProjectStop {
        stop: Some(project),
    });
    let stopped = (Some(Hold::Stopped), true);
    assert_eq!(holds(&live), [held(), held(), stopped.clone()]);

    live.apply(Response::RetryStop { stop: None });
    assert_eq!(live.retry_stop(), None);
    assert_eq!(holds(&live), [(None, false), stopped.clone(), stopped]);

    // To allow them does not start one whose drop by a rule was refused.
    let [closed, refused] = queued_and_closed();
    for (queued, is_held) in [(closed, true), (refused, false)] {
        let mut live = LiveTasks::default();
        live.apply(Response::Snapshot(Snapshot {
            seq: 1,
            tasks: vec![queued],
        }));
        live.apply(Response::RetryStop { stop: Some(stop) });
        assert_eq!(holds(&live), [(is_held.then_some(Hold::Retries), false)]);
    }
}
