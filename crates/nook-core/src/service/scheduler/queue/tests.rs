use std::time::Duration;

use nook_protocol::event::ProcessGroupStarted;
use tokio::time::timeout;

use crate::records::queue::Priority::{self, Normal, Urgent};
use crate::records::store::fixture::{change, created};
use crate::records::task::{TaskId, TaskState};
use crate::service::protocol::{Response, TeardownLeft};
use crate::service::scheduler::fixture::{App, DEADLINE, DO_NOTHING, LeftTeardown, listed, until};
use crate::service::scheduler::{NewTask, QueuePause};
use crate::service::subscription::LiveTasks;

const OFTEN: Duration = Duration::from_millis(10);

struct Fixture {
    app: App,
}

impl Fixture {
    fn new(slots: u64) -> Self {
        let app = App::new(&format!("max_parallel = {slots}\n{DO_NOTHING}"));
        let mut store = app.open_store();
        for _ in 0..slots {
            let active = |id| created(&format!("nook/{id}"));
            store.create_task(active).unwrap();
        }
        Self { app }
    }

    async fn request(&self, priority: Priority, after: &[TaskId]) {
        let new = NewTask {
            priority,
            after: after.to_vec(),
            ..self.app.new_task()
        };
        self.app.scheduler.request(new).await.unwrap();
    }

    fn free_a_slot(&self) {
        let failed = change(TaskState::Preparing, TaskState::Failed, "test");
        let mut store = self.app.open_store();
        store.change_state(first(), failed).unwrap();
    }

    async fn next(&self) -> Option<String> {
        let App {
            scheduler, project, ..
        } = &self.app;
        let tasks = scheduler.tasks(project).await.unwrap();
        let next = scheduler.next_of(project, &tasks).await;
        let next = next.unwrap()?;
        Some(format!("task {}: {}", next.task, next.reason))
    }
}

fn first() -> TaskId {
    TaskId::new(1).unwrap()
}

#[tokio::test]
async fn the_next_task_is_the_urgent_one_and_says_which_task_it_waits_for() {
    let fixture = Fixture::new(1);
    assert_eq!(fixture.next().await, None);

    fixture.request(Normal, &[]).await;
    let queued = "task 2: the only slot is in use";
    assert_eq!(fixture.next().await.as_deref(), Some(queued));

    fixture.request(Urgent, &[first()]).await;
    let waits = "task 3: waits for task 1 (preparing)";
    assert_eq!(fixture.next().await.as_deref(), Some(waits));
}

#[tokio::test]
async fn a_queued_task_says_why_it_does_not_start() {
    for (slots, in_use) in [
        (1, "the only slot is in use"),
        (2, "all 2 slots are in use"),
    ] {
        let fixture = Fixture::new(slots);
        fixture.request(Normal, &[]).await;
        let told = |reason| Some(format!("task {}: {reason}", slots + 1));
        assert_eq!(fixture.next().await, told(in_use));

        fixture.free_a_slot();
        let soon = "a slot is free, so it starts in a moment";
        assert_eq!(fixture.next().await, told(soon));

        let _pause = QueuePause::new(&fixture.app.scheduler, &fixture.app.project);
        let paused = "a task is being cleaned or dropped";
        assert_eq!(fixture.next().await, told(paused));
    }
}

/// So that a person can retry the task.
fn fails() -> String {
    let [passes, fails] = ["true", "false"].map(|it| format!("\"test\"\ncommand = \"{it}\""));
    DO_NOTHING.replace(&passes, &fails)
}

#[tokio::test]
async fn a_person_can_retry_a_task_beside_the_teardown_of_an_earlier_daemon() {
    let app = App::new(&fails());
    let id = app.run("a prompt").await.id;
    let _left = LeftTeardown::of(&mut app.open_store(), id).await;

    let retried = app.scheduler.retry(app.project.clone(), id, None, None);

    assert_ne!(retried.await.unwrap().state, TaskState::Queued);
    assert_eq!(app.end(id).await.runs, 2);
}

fn held_by(group: u32) -> String {
    format!(
        "its last teardown may still run, in process group {group}; that group may belong to \
         another program by now, and if it does, drop the task and retry it to go on"
    )
}

/// docs/task-model.md#what-else-holds-a-task-back
#[tokio::test]
async fn a_person_can_go_on_beside_a_group_that_nobody_can_tell_from_a_teardown() {
    let app = App::new(&format!("max_parallel = 1\n{}", fails()));
    let (scheduler, project) = (&app.scheduler, &app.project);
    let id = app.run("a prompt").await.id;
    let mut store = app.open_store();
    let unknown = |started| ProcessGroupStarted {
        leader_started: None,
        ..started
    };
    let left = LeftTeardown::recorded(&mut store, id, unknown).await;
    let active = store.create_task(|id| created(&format!("nook/{id}")));
    let retry = || async {
        let retried = scheduler.retry(project.clone(), id, None, None).await;
        assert_eq!(retried.unwrap().state, TaskState::Queued);
    };
    retry().await;
    let failed = change(TaskState::Preparing, TaskState::Failed, "test");
    store.change_state(active.unwrap().id, failed).unwrap();
    scheduler.start_queued().await;
    assert_eq!(store.task(id).unwrap().state, TaskState::Queued);
    let (_, next) = listed(scheduler, project).await;
    assert_eq!(next.unwrap().reason, held_by(left.group()));

    let dropped = scheduler.drop_task(project.clone(), id, None).await;
    assert_eq!(dropped.unwrap().task.state, TaskState::Dropped);
    let other = store.create_task(|id| created(&format!("nook/{id}")));
    retry().await;
    let failed = change(TaskState::Preparing, TaskState::Failed, "test");
    store.change_state(other.unwrap().id, failed).unwrap();
    scheduler.start_queued().await;

    assert_eq!(app.end(id).await.state, TaskState::Failed);
}

/// A task that was dropped while it ran has its teardown before the run is over.
#[tokio::test]
async fn a_queued_task_waits_for_a_teardown_that_began_while_it_ran() {
    for (step, holds) in [("teardown", true), ("agent", false)] {
        let app = App::new(&fails());
        let id = app.run("a prompt").await.id;
        let mut store = app.open_store();
        let begins = change(TaskState::Failed, TaskState::Preparing, "test");
        store.change_state(id, begins).unwrap();
        let of_step = |started: ProcessGroupStarted| started.of_step(step.to_owned());
        let left = LeftTeardown::recorded(&mut store, id, of_step).await;
        let error = change(TaskState::Preparing, TaskState::Error, "test");
        store.change_state(id, error).unwrap();
        let queued = change(TaskState::Error, TaskState::Queued, "test");
        store.change_state(id, queued).unwrap();

        let (tasks, _) = listed(&app.scheduler, &app.project).await;

        let task = tasks.iter().find(|task| task.id == id).unwrap();
        let hold = task.turn.as_ref().unwrap().own_hold();
        let why = hold.map(|hold| hold.to_string());
        assert_eq!(why, holds.then(|| held_by(left.group())), "{step}");
    }
}

/// docs/task-model.md#what-else-holds-a-task-back
#[tokio::test]
async fn a_queued_task_starts_by_itself_once_the_teardown_of_an_earlier_daemon_is_over() {
    for is_queued_before in [true, false] {
        let app = App::new(&format!("max_parallel = 1\n{}", fails()));
        let (scheduler, project) = (&app.scheduler, &app.project);
        let ended = app.run("a prompt").await;
        let id = ended.id;
        let mut store = app.open_store();
        let active = store.create_task(|id| created(&format!("nook/{id}")));
        let retry = || async {
            let retried = scheduler.retry(project.clone(), id, None, None).await;
            assert_eq!(retried.unwrap().state, TaskState::Queued);
        };
        if is_queued_before {
            retry().await;
        }
        let left = LeftTeardown::of(&mut store, id).await;
        if !is_queued_before {
            retry().await;
        }

        let failed = change(TaskState::Preparing, TaskState::Failed, "test");
        store.change_state(active.unwrap().id, failed).unwrap();
        scheduler.start_queued().await;

        let waits = store.task(id).unwrap();
        assert_eq!((waits.state, waits.runs), (TaskState::Queued, 2));
        let group = left.group();
        let why = held_by(group);
        let (tasks, next) = listed(scheduler, project).await;
        assert_eq!(next.unwrap().reason, why);
        let of_daemon = tasks.iter().find(|task| task.id == id).unwrap();
        let hold = of_daemon.turn.as_ref().unwrap().own_hold();
        assert_eq!(hold.unwrap().to_string(), why);
        let mut live = LiveTasks::default();
        let mut follows = scheduler.subscribe(project.clone(), None).await.unwrap();
        let messages = follows.next().await.unwrap();
        let tasks = vec![TeardownLeft { task: id, group }];
        assert!(messages.contains(&Response::TeardownsLeft { tasks }));
        for message in messages {
            live.apply(message);
        }
        let hold = live.task(id).unwrap().turn.as_ref().unwrap().own_hold();
        assert_eq!(hold.unwrap().to_string(), why);

        // It keeps no other task from its slot. Its end makes nook look at the queue too, so
        // without it, only the looks from time to time can start the task below.
        if is_queued_before {
            let other = timeout(DEADLINE, app.run("a prompt")).await.unwrap();
            assert_eq!(other.runs, 1);
            assert_eq!(store.task(id).unwrap().state, TaskState::Queued);
        }

        let looks = tokio::spawn(scheduler.clone().wait_for_room(OFTEN));
        drop(left);
        until("the task starts", || {
            store.task(id).unwrap().state != TaskState::Queued
        })
        .await;
        let task = app.end(id).await;
        assert_eq!((task.state, task.runs), (ended.state, 2));
        assert_eq!(scheduler.held().borrow().by_teardown(project), []);
        looks.abort();
    }
}
