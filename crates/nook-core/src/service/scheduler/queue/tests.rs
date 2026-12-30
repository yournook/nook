use crate::records::queue::Priority::{self, Normal, Urgent};
use crate::records::store::fixture::{change, created};
use crate::records::task::{TaskId, TaskState};
use crate::service::scheduler::fixture::{App, DO_NOTHING};
use crate::service::scheduler::{NewTask, QueuePause};

/// The active tasks of the project are only recorded, so nothing runs and no slot gets
/// free by itself.
struct Fixture {
    app: App,
}

impl Fixture {
    /// All of the `slots` are in use, by the tasks from 1 on.
    fn new(slots: u64) -> Self {
        let app = App::new(&format!("max_parallel = {slots}\n{DO_NOTHING}"));
        let mut store = app.open_store();
        for _ in 0..slots {
            let active = |id| created(&format!("nook/{id}"));
            store.create_task(active).unwrap();
        }
        Self { app }
    }

    /// Asks for a task that needs the tasks in `after`.
    async fn request(&self, priority: Priority, after: &[TaskId]) {
        let new = NewTask {
            priority,
            after: after.to_vec(),
            ..self.app.new_task()
        };
        self.app.scheduler.request(new).await.unwrap();
    }

    /// Ends task 1, without the scheduler, which would start the next one.
    fn free_a_slot(&self) {
        let failed = change(TaskState::Preparing, TaskState::Failed, "test");
        let mut store = self.app.open_store();
        store.change_state(first(), failed).unwrap();
    }

    /// The task that starts next, and why it has not started yet.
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
