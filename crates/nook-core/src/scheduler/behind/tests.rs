//! Taking a way in the daemon, where everything is changed or nothing is.

use crate::Error;
use crate::behind::{Behind, Planned, Way};
use crate::event::{BuiltOn, Retry, TaskCreated};
use crate::scheduler::fixture::{App, DO_NOTHING, was_woken};
use crate::store::fixture::{change, created};
use crate::task::TaskState::{self, Dropped, Failed, Preparing, Queued, Waiting};
use crate::task::{Task, TaskId};
use crate::worktree::create_at;

fn id(number: u64) -> TaskId {
    TaskId::new(number).unwrap()
}

fn behind(direct: &[u64], through: &[u64]) -> Behind {
    let ids = |numbers: &[u64]| numbers.iter().map(|&number| id(number)).collect();
    Behind {
        direct: ids(direct),
        through: ids(through),
    }
}

/// The only slot is in use by task 2, which is only recorded, so nothing runs. Task 1 was
/// dropped. Tasks 3 and 4 wait for it, and task 5 for task 4.
struct Fixture {
    app: App,
}

impl Fixture {
    fn new() -> Self {
        let app = App::new(&format!("max_parallel = 1\n{DO_NOTHING}"));
        let fixture = Self { app };
        fixture.add(Preparing, &[]);
        fixture.move_to(1, Failed);
        fixture.move_to(1, Dropped);
        fixture.add(Preparing, &[]);
        fixture.add(Waiting, &[1]);
        fixture.add(Waiting, &[1]);
        fixture.add(Waiting, &[4]);
        fixture
    }

    fn add(&self, state: TaskState, after: &[u64]) {
        let init = |task| TaskCreated {
            state,
            after: after.iter().map(|&number| id(number)).collect(),
            prompt: Some(format!("the prompt of {task}")),
            worktree: self.app.home.path().join(format!("worktree-{task}")),
            ..created(&format!("nook/{task}"))
        };
        self.app.open_store().create_task(init).unwrap();
    }

    fn move_to(&self, number: u64, to: TaskState) {
        let change = change(self.task(number).state, to, "test");
        let mut store = self.app.open_store();
        store.change_state(id(number), change).unwrap();
    }

    /// Lets the task `number`, which is in the state `from`, wait to run again.
    fn retry(&self, number: u64, from: TaskState) {
        let mut again = change(from, Waiting, "retry");
        again.retry = Some(Retry {
            prompt: None,
            agent: "fake".to_owned(),
            interactive: false,
            fix: Vec::new(),
        });
        let mut store = self.app.open_store();
        store.change_state(id(number), again).unwrap();
        assert!(!self.task(number).never_ran());
    }

    /// Makes the branch and the worktree of the task 3, as its first run does.
    fn make_worktree(&self) {
        let repo = &self.app.repo;
        create_at(repo.path(), &self.task(3), &repo.head()).unwrap();
    }

    /// Makes it as if somebody else had removed it from Git.
    fn forget_worktree(&self) {
        let worktree = self.task(3).worktree;
        let worktree = worktree.to_str().unwrap();
        let repo = &self.app.repo;
        repo.git(&["worktree", "remove", worktree]);
    }

    /// Records the worktree. The daemon can be killed before it does.
    fn record_worktree(&self) {
        let built_on = BuiltOn {
            start: self.app.repo.head(),
            of: Vec::new(),
            from_github: None,
        };
        let mut store = self.app.open_store();
        store.record_worktree_at(id(3), built_on).unwrap();
    }

    fn task(&self, number: u64) -> Task {
        self.app.open_store().task(id(number)).unwrap()
    }

    /// The states of the tasks from 3 on.
    fn states(&self) -> Vec<TaskState> {
        let tasks = self.app.open_store().tasks().unwrap();
        tasks.iter().skip(2).map(|task| task.state).collect()
    }

    fn last_seq(&self) -> u64 {
        self.app.open_store().last_seq().unwrap()
    }

    async fn plan(&self, way: Option<Way>, seen: Option<Behind>) -> Result<Planned, Error> {
        let App {
            scheduler, project, ..
        } = &self.app;
        scheduler
            .plan_behind(project.clone(), id(1), way, seen)
            .await
    }

    /// Takes `way` for the tasks that wait at first. Returns the IDs of those that it changed,
    /// with the states that the answer has.
    async fn take(&self, way: Way) -> Vec<(u64, TaskState)> {
        let planned = self.plan(Some(way), Some(behind(&[3, 4], &[5]))).await;
        let Planned::Changed(tasks) = planned.unwrap() else {
            panic!("the way was not taken");
        };
        let said = tasks.iter().map(|task| (task.id.get(), task.state));
        said.collect()
    }
}

#[tokio::test]
async fn without_the_tasks_that_were_seen_they_are_only_shown() {
    let fixture = Fixture::new();
    let before = fixture.last_seq();
    let titles = [3, 4, 5].map(|task| format!("the prompt of {task}"));
    let shown = Planned::Shown(behind(&[3, 4], &[5]), titles.into());

    for way in [None, Some(Way::DropAll), Some(Way::DoNotWait)] {
        assert_eq!(fixture.plan(way, None).await.unwrap(), shown, "{way:?}");
    }
    let seen = Some(behind(&[3, 4], &[5]));
    assert_eq!(fixture.plan(None, seen).await.unwrap(), shown);
    assert_eq!(fixture.last_seq(), before);
}

#[tokio::test]
async fn both_tasks_stop_to_wait_and_the_chain_goes_on_behind_them() {
    let fixture = Fixture::new();
    let changed = fixture.take(Way::DoNotWait).await;
    assert_eq!(changed, [(3, Queued), (4, Queued)]);
    assert_eq!(fixture.states(), [Queued, Queued, Waiting]);
    assert_eq!(fixture.task(5).stuck_behind(), []);
    assert_eq!(fixture.task(4).after, []);
    // Nothing was closed, so nothing can be left behind.
    assert!(!was_woken(&fixture.app.scheduler).await);
}

#[tokio::test]
async fn both_tasks_wait_for_another_one_instead() {
    let fixture = Fixture::new();
    let changed = fixture.take(Way::WaitFor(id(2))).await;
    assert_eq!(changed, [(3, Waiting), (4, Waiting)]);
    assert_eq!(fixture.states(), [Waiting; 3]);
    for task in [3, 4] {
        assert_eq!(fixture.task(task).after, [id(2)]);
        assert_eq!(fixture.task(task).stuck_behind(), []);
    }
}

#[tokio::test]
async fn all_are_dropped_also_the_end_of_the_chain() {
    let fixture = Fixture::new();
    // It started before task 1 was dropped, and is left as it is.
    fixture.add(Failed, &[1]);
    let changed = fixture.take(Way::DropAll).await;
    assert_eq!(changed, [(3, Dropped), (4, Dropped), (5, Dropped)]);
    assert_eq!(fixture.states(), [Dropped, Dropped, Dropped, Failed]);
    assert_eq!(fixture.task(5).reason, "dropped by the user with task 1");
    assert!(was_woken(&fixture.app.scheduler).await);
}

#[tokio::test]
async fn a_task_that_may_start_now_starts_in_a_free_slot() {
    let fixture = Fixture::new();
    fixture.move_to(2, Failed);
    fixture.take(Way::DoNotWait).await;
    let ended = fixture.app.end(id(3)).await;
    assert_eq!(ended.runs, 1);
}

#[tokio::test]
async fn nothing_is_changed_if_others_wait_now_than_were_seen() {
    let fixture = Fixture::new();
    // Another client adds a task behind the chain between the question and the answer.
    fixture.add(Waiting, &[5]);
    let before = fixture.last_seq();
    for way in [Way::DoNotWait, Way::WaitFor(id(2)), Way::DropAll] {
        let planned = fixture.plan(Some(way), Some(behind(&[3, 4], &[5]))).await;
        let Planned::Shown(now, titles) = planned.unwrap() else {
            panic!("{way:?} was taken");
        };
        assert_eq!(now, behind(&[3, 4], &[5, 6]));
        assert_eq!(titles.len(), 4);
    }
    assert_eq!(fixture.last_seq(), before);
}

#[tokio::test]
async fn the_second_of_two_clients_is_shown_what_the_first_one_left() {
    let fixture = Fixture::new();
    let seen = || Some(behind(&[3, 4], &[5]));
    let (first, second) = tokio::join!(
        fixture.plan(Some(Way::DoNotWait), seen()),
        fixture.plan(Some(Way::DropAll), seen()),
    );
    // Either can be first, but only one of them does something.
    let nothing_left = Planned::Shown(Behind::default(), Vec::new());
    match (first.unwrap(), second.unwrap()) {
        (Planned::Changed(_), shown) => {
            assert_eq!(shown, nothing_left);
            assert_eq!(fixture.states(), [Queued, Queued, Waiting]);
        }
        (shown, Planned::Changed(_)) => {
            assert_eq!(shown, nothing_left);
            assert_eq!(fixture.states(), [Dropped; 3]);
        }
        both => panic!("{both:?}"),
    }
}

const HAS_WORKTREE: &str =
    "task 3 still has the worktree of an earlier run, so drop it by itself first";

#[tokio::test]
async fn all_are_dropped_if_one_that_was_to_run_before_has_no_worktree() {
    // It was dropped before its first run, and retried. What is at the path is of somebody else.
    let fixture = Fixture::new();
    fixture.move_to(3, Dropped);
    fixture.retry(3, Dropped);
    std::fs::create_dir(fixture.task(3).worktree).unwrap();
    let changed = fixture.take(Way::DropAll).await;
    assert_eq!(changed, [(3, Dropped), (4, Dropped), (5, Dropped)]);
    assert!(fixture.task(3).worktree.exists());

    // It has run, and only its branch is left since it was dropped. That stays.
    let fixture = Fixture::new();
    fixture.make_worktree();
    fixture.record_worktree();
    fixture.move_to(3, Failed);
    fixture.forget_worktree();
    fixture.move_to(3, Dropped);
    fixture.retry(3, Dropped);
    fixture.take(Way::DropAll).await;
    assert_eq!(fixture.states(), [Dropped; 3]);
    let branch = &fixture.task(3).branch;
    let kept = fixture.app.repo.git(&["branch", "--list", branch]);
    assert_eq!(kept.trim(), branch);

    // Somebody removed the worktree while it waited to run again.
    let fixture = Fixture::new();
    fixture.make_worktree();
    fixture.record_worktree();
    fixture.move_to(3, Failed);
    fixture.retry(3, Failed);
    fixture.forget_worktree();
    fixture.take(Way::DropAll).await;
    assert_eq!(fixture.states(), [Dropped; 3]);
}

#[tokio::test]
async fn a_worktree_that_nook_did_not_record_or_git_forgot_is_not_left_behind() {
    // The daemon was killed right after it made the worktree.
    let unrecorded = Fixture::new();
    unrecorded.make_worktree();
    unrecorded.move_to(3, Failed);
    unrecorded.retry(3, Failed);

    // Git forgets a worktree while its disk is away. What is in it can be work.
    let forgotten = Fixture::new();
    forgotten.make_worktree();
    forgotten.record_worktree();
    forgotten.move_to(3, Failed);
    forgotten.retry(3, Failed);
    forgotten.forget_worktree();
    std::fs::create_dir(forgotten.task(3).worktree).unwrap();

    for fixture in [unrecorded, forgotten] {
        let seen = Some(behind(&[3, 4], &[5]));
        let refused = fixture.plan(Some(Way::DropAll), seen).await;
        assert_eq!(refused.unwrap_err().to_string(), HAS_WORKTREE);
        assert_eq!(fixture.states(), [Waiting; 3]);
    }
}

#[tokio::test]
async fn one_mistake_changes_no_task_and_is_told_before_anything_is_confirmed() {
    let fixture = Fixture::new();
    // Task 3 is to run again, so it has a worktree with work.
    fixture.make_worktree();
    fixture.record_worktree();
    fixture.move_to(3, Failed);
    fixture.retry(3, Failed);
    let before = fixture.last_seq();

    for seen in [None, Some(behind(&[3, 4], &[5]))] {
        let refused = fixture.plan(Some(Way::DropAll), seen.clone()).await;
        assert_eq!(refused.unwrap_err().to_string(), HAS_WORKTREE);
        let refused = fixture.plan(Some(Way::WaitFor(id(4))), seen).await;
        let refused = refused.unwrap_err().to_string();
        assert!(refused.contains("in a circle"), "{refused}");
    }

    assert_eq!(fixture.last_seq(), before);
    assert_eq!(fixture.states(), [Waiting; 3]);

    // If others wait by then, they are shown first, because the mistake may be about one that
    // the user has not seen.
    fixture.add(Waiting, &[5]);
    let planned = fixture.plan(Some(Way::DropAll), Some(behind(&[3, 4], &[5])));
    let planned = planned.await.unwrap();
    assert!(matches!(planned, Planned::Shown(..)), "{planned:?}");
}

#[tokio::test]
async fn a_task_that_goes_on_after_all_and_an_unknown_one_are_refused() {
    let fixture = Fixture::new();
    fixture.move_to(1, Queued);
    let refused = fixture.plan(Some(Way::DropAll), Some(behind(&[3, 4], &[5])));
    assert_eq!(
        refused.await.unwrap_err().to_string(),
        "task 1 is queued; only the tasks behind one that was dropped or cleaned need this"
    );
    let App {
        scheduler, project, ..
    } = &fixture.app;
    let unknown = scheduler.plan_behind(project.clone(), id(9), None, None);
    let error = unknown.await.unwrap_err();
    assert!(matches!(error, Error::TaskNotFound { .. }), "{error}");
    let other = "other".parse().unwrap();
    let error = { scheduler.plan_behind(other, id(1), None, None).await }.unwrap_err();
    assert!(matches!(error, Error::ProjectNotFound { .. }), "{error}");
    assert_eq!(fixture.states(), [Waiting; 3]);
}
