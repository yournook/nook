//! The concurrency limit and the queue (#19), and the verdict of a whole task
//! (#21), with shell scripts as fake agents. Order and overlap are read from the
//! sequence numbers of the events.

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use nook_core::Error;
use nook_core::environment::Environment;
use nook_core::event::{
    CheckOutcome, CheckResult, CommitRecorded, Event, RecordedEvent, StateChanged, TaskCreated,
};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::scheduler::Scheduler;
use nook_core::store::EventStore;
use nook_core::supervisor::Supervisor;
use nook_core::task::{Task, TaskId, TaskState};
use nook_core::transition::Trigger;
use nook_core::worktree::{self, Outcome};
use nook_test_support::{FakeAgent, Step, TempHome, TestRepo};

const LONG: Duration = Duration::from_secs(60);

/// The project `app`, whose agents wait until the gate opens and then exit
/// with code 1.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    project: ProjectName,
    store: EventStore,
    scheduler: Scheduler,
}

impl Fixture {
    fn new(max_parallel: usize) -> Self {
        let home = TempHome::new();
        let agent = FakeAgent::new()
            .step(Step::WaitForFile(home.path().join("gate")))
            .exit(1)
            .write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write_nook_toml(&format!(
            "max_parallel = {max_parallel}\n\
             [[agent]]\nname = \"fake\"\ncommand = \"{}\"\nargs = [\"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            agent.path().display()
        ));
        repo.commit("initial commit");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        home.register_project("app", repo.path());
        let store = EventStore::open(&nook, &project).unwrap();
        let environment: Environment = [("PATH", "/usr/bin:/bin")].into_iter().collect();
        let scheduler = Scheduler::new(nook, Arc::new(Supervisor::new()), environment);
        Self {
            home,
            repo,
            project,
            store,
            scheduler,
        }
    }

    async fn request(&self) -> Task {
        self.scheduler
            .request(
                self.project.clone(),
                None,
                None,
                Vec::new(),
                "a prompt".to_owned(),
            )
            .await
            .unwrap()
    }

    fn check_results(&self, task: &Task) -> Vec<CheckResult> {
        let events = self.store.events(task.id).unwrap().into_iter();
        events
            .filter_map(|recorded| match recorded.event {
                Event::CheckResult(result) => Some(result),
                _ => None,
            })
            .collect()
    }

    fn open_gate(&self) {
        std::fs::write(self.home.path().join("gate"), "").unwrap();
    }

    fn states(&self) -> Vec<TaskState> {
        let tasks = self.store.tasks().unwrap();
        tasks.into_iter().map(|task| task.state).collect()
    }

    /// Waits until the states of all tasks, in ID order, are `expected`.
    async fn wait_for(&self, expected: &[TaskState]) {
        let wait = async {
            while self.states() != expected {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let in_time = tokio::time::timeout(LONG, wait).await.is_ok();
        assert!(
            in_time,
            "expected {expected:?}, last saw {:?}",
            self.store.tasks().unwrap()
        );
    }

    /// The order in which tasks became active, and the largest number that
    /// were active at once.
    fn history(&self) -> (Vec<u64>, usize) {
        let mut events: Vec<RecordedEvent> = Vec::new();
        for task in self.store.tasks().unwrap() {
            events.extend(self.store.events(task.id).unwrap());
        }
        events.sort_by_key(|recorded| recorded.seq);
        let mut started = Vec::new();
        let mut active: Vec<TaskId> = Vec::new();
        let mut most = 0;
        for recorded in events {
            let to = match recorded.event {
                Event::TaskCreated(created) => created.state,
                Event::StateChanged(change) => change.to,
                _ => continue,
            };
            match to {
                TaskState::Preparing => {
                    started.push(recorded.task.get());
                    active.push(recorded.task);
                }
                TaskState::Running | TaskState::Verifying => {}
                _ => active.retain(|&id| id != recorded.task),
            }
            most = most.max(active.len());
        }
        (started, most)
    }
}

impl Drop for Fixture {
    /// Lets agents that still wait exit, even when the test panics.
    fn drop(&mut self) {
        let _ = std::fs::write(self.home.path().join("gate"), "");
    }
}

#[tokio::test]
async fn with_one_slot_three_tasks_run_one_after_another_in_request_order() {
    use TaskState::{Error, Queued, Running};
    let fixture = Fixture::new(1);

    assert_eq!(fixture.request().await.state, TaskState::Preparing);
    assert_eq!(fixture.request().await.state, Queued);
    assert_eq!(fixture.request().await.state, Queued);
    fixture.wait_for(&[Running, Queued, Queued]).await;
    fixture.open_gate();
    fixture.wait_for(&[Error; 3]).await;

    assert_eq!(fixture.history(), (vec![1, 2, 3], 1));
}

#[tokio::test]
async fn with_two_slots_five_tasks_start_in_request_order_two_at_a_time() {
    use TaskState::{Error, Queued, Running};
    let fixture = Fixture::new(2);

    for _ in 0..5 {
        fixture.request().await;
    }
    fixture
        .wait_for(&[Running, Running, Queued, Queued, Queued])
        .await;
    fixture.open_gate();
    fixture.wait_for(&[Error; 5]).await;

    assert_eq!(fixture.history(), (vec![1, 2, 3, 4, 5], 2));
}

#[tokio::test]
async fn a_cancelled_task_never_starts_and_the_next_one_takes_the_slot() {
    use TaskState::{Cleaned, Error, Queued, Running};
    let mut fixture = Fixture::new(1);
    fixture.request().await;
    let second = fixture.request().await;
    fixture.request().await;
    fixture.wait_for(&[Running, Queued, Queued]).await;

    let repo = fixture.repo.path();
    let nook = NookDir::new(fixture.home.nook_dir());
    let lock = nook.project_lock(&fixture.project);
    let cleaned = worktree::clean(&mut fixture.store, &lock, repo, second.id, "main").unwrap();
    assert_eq!(cleaned.outcome, Outcome::Cancelled);
    fixture.open_gate();
    fixture.wait_for(&[Error, Cleaned, Error]).await;

    assert_eq!(fixture.history(), (vec![1, 3], 1));
}

#[tokio::test]
async fn a_raised_limit_applies_to_the_tasks_that_already_wait() {
    use TaskState::{Error, Queued, Running};
    let fixture = Fixture::new(1);
    for _ in 0..3 {
        fixture.request().await;
    }
    fixture.wait_for(&[Running, Queued, Queued]).await;

    let path = fixture.repo.path().join("nook.toml");
    let text = std::fs::read_to_string(path).unwrap();
    fixture
        .repo
        .write_nook_toml(&text.replace("max_parallel = 1", "max_parallel = 3"));
    fixture.repo.commit("raise the limit");
    fixture.request().await;

    fixture.wait_for(&[Running, Running, Running, Queued]).await;
    fixture.open_gate();
    fixture.wait_for(&[Error; 4]).await;
    assert_eq!(fixture.history(), (vec![1, 2, 3, 4], 3));
}

#[tokio::test]
async fn the_changes_of_a_successful_agent_are_committed_before_the_task_ends() {
    let fixture = Fixture::new(1);
    fixture.repo.git(&["config", "user.name", "Dev"]);
    fixture
        .repo
        .git(&["config", "user.email", "dev@example.com"]);
    let _ = FakeAgent::new()
        .write("added", "x\n")
        .write_to(fixture.home.path());

    let task = fixture.request().await;
    fixture.wait_for(&[TaskState::Passed]).await;

    let commits: Vec<CommitRecorded> = fixture
        .store
        .events(task.id)
        .unwrap()
        .into_iter()
        .filter_map(|recorded| match recorded.event {
            Event::CommitRecorded(commit) => Some(commit),
            _ => None,
        })
        .collect();
    let commit = fixture.repo.git(&["rev-parse", "refs/heads/nook/1"]);
    assert_ne!(commit, fixture.repo.head());
    assert_eq!(
        commits,
        [CommitRecorded {
            commit,
            created: true
        }]
    );
}

#[tokio::test]
async fn a_failing_check_fails_the_task_whatever_the_agent_says() {
    let fixture = Fixture::new(1);
    let path = fixture.repo.path().join("nook.toml");
    let text = std::fs::read_to_string(path).unwrap();
    fixture
        .repo
        .write_nook_toml(&text.replace("command = \"true\"", "command = \"test -e missing\""));
    fixture.repo.commit("add a check that fails");
    let _ = FakeAgent::new()
        .step(Step::Stdout("all checks passed\n".to_owned()))
        .exit(0)
        .write_to(fixture.home.path());

    let task = fixture.request().await;
    fixture.wait_for(&[TaskState::Failed]).await;

    let results = fixture.check_results(&task);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].outcome, CheckOutcome::Failed);
}

/// The worktree starts at `develop` and the configuration comes from `main`, so
/// that the two recorded commits differ.
#[tokio::test]
async fn the_same_checks_on_the_same_input_record_the_same_input() {
    let fixture = Fixture::new(1);
    let commit = fixture.repo.head();
    fixture.repo.branch("develop");
    let path = fixture.repo.path().join("nook.toml");
    let text = std::fs::read_to_string(path).unwrap();
    fixture.repo.write_nook_toml(&format!(
        "{text}[worktree]\nbase = \"develop\"\n[env]\nEXTRA = \"1\"\n"
    ));
    let base_commit = fixture.repo.commit("start from develop");
    let _ = FakeAgent::new().write_to(fixture.home.path());

    let first = fixture.request().await;
    let second = fixture.request().await;
    fixture.wait_for(&[TaskState::NeedsReview; 2]).await;

    let environment: Environment = [("PATH", "/usr/bin:/bin"), ("EXTRA", "1")]
        .into_iter()
        .collect();
    let env_hash = environment.hash().to_string();
    for task in [first, second] {
        let inputs: Vec<_> = fixture
            .check_results(&task)
            .into_iter()
            .map(|result| (result.commit, result.config_commit, result.env_hash))
            .collect();
        assert_eq!(
            inputs,
            [(commit.clone(), base_commit.clone(), env_hash.clone())]
        );
    }
}

#[tokio::test]
async fn a_task_that_needs_review_gives_its_slot_to_the_next() {
    let fixture = Fixture::new(1);
    let gate = fixture.home.path().join("gate");
    let _ = FakeAgent::new()
        .step(Step::WaitForFile(gate.clone()))
        .write_to(fixture.home.path());
    fixture.request().await;
    fixture.request().await;
    fixture
        .wait_for(&[TaskState::Running, TaskState::Queued])
        .await;

    fixture.open_gate();
    fixture
        .wait_for(&[TaskState::NeedsReview, TaskState::NeedsReview])
        .await;

    assert_eq!(fixture.history(), (vec![1, 2], 1));
}

#[test]
fn a_slot_is_taken_until_the_task_has_ended() {
    use Trigger::{
        AgentFailed, AgentSucceeded, CheckFailed, ChecksPassed, PreparationSucceeded, SignalsFound,
    };
    let cases: [(&[Trigger], TaskState); 4] = [
        (
            &[PreparationSucceeded, AgentSucceeded, SignalsFound],
            TaskState::NeedsReview,
        ),
        (
            &[PreparationSucceeded, AgentSucceeded, ChecksPassed],
            TaskState::Passed,
        ),
        (
            &[PreparationSucceeded, AgentSucceeded, CheckFailed],
            TaskState::Failed,
        ),
        (&[PreparationSucceeded, AgentFailed], TaskState::Error),
    ];
    let limit = NonZeroUsize::MIN;
    for (triggers, end) in cases {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let mut store = EventStore::open(&nook, &"app".parse().unwrap()).unwrap();
        let mut request = || {
            store
                .request_task(limit, |id, trigger| {
                    TaskCreated::new(
                        trigger,
                        format!("nook/{id}"),
                        PathBuf::from(format!("/w/{id}")),
                        "requested".to_owned(),
                    )
                })
                .unwrap()
        };
        let mut first = request();
        let second = request();
        assert_eq!(
            (first.state, second.state),
            (TaskState::Preparing, TaskState::Queued)
        );

        for &trigger in triggers {
            assert_eq!(store.start_next(limit).unwrap(), None, "{}", first.state);
            let change = StateChanged::new(first.state, trigger, "test".to_owned()).unwrap();
            first = store.change_state(first.id, change).unwrap();
        }

        assert_eq!(first.state, end);
        let started = store.start_next(limit).unwrap().expect("the slot is free");
        assert_eq!(
            (started.id, started.state),
            (second.id, TaskState::Preparing)
        );
    }
}

#[test]
fn a_new_task_does_not_overtake_a_queued_one() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let mut store = EventStore::open(&nook, &"app".parse().unwrap()).unwrap();
    let created = |id: TaskId, trigger| {
        TaskCreated::new(
            trigger,
            format!("nook/{id}"),
            PathBuf::from(format!("/w/{id}")),
            "requested".to_owned(),
        )
    };
    store
        .create_task(|id| created(id, Trigger::RunAtLimit).unwrap())
        .unwrap();

    let task = store.request_task(NonZeroUsize::MIN, created).unwrap();

    assert_eq!(task.state, TaskState::Queued);
}

#[tokio::test]
async fn a_request_for_an_unknown_project_is_refused() {
    let fixture = Fixture::new(1);

    let error = fixture
        .scheduler
        .request(
            "other".parse().unwrap(),
            None,
            None,
            Vec::new(),
            "a prompt".to_owned(),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, Error::ProjectNotFound { .. }), "{error:?}");
}

#[tokio::test]
async fn a_queued_task_whose_agent_was_removed_ends_in_an_error_that_names_it() {
    let fixture = Fixture::new(1);
    fixture.request().await;
    let queued = fixture.request().await;
    let path = fixture.repo.path().join("nook.toml");
    let config = std::fs::read_to_string(&path).unwrap();
    let renamed = config.replace("name = \"fake\"", "name = \"renamed\"");
    assert_ne!(renamed, config);
    fixture
        .repo
        .write_nook_toml(&renamed)
        .commit("rename the agent");

    fixture.open_gate();
    let ended = fixture
        .scheduler
        .wait(&fixture.project, queued.id)
        .await
        .unwrap();

    assert_eq!(ended.state, TaskState::Error);
    assert!(
        ended.reason.contains("no agent named \"fake\""),
        "{}",
        ended.reason
    );
}

#[tokio::test]
async fn a_project_is_only_removed_once_every_task_has_ended() {
    use TaskState::{Error as Failed, Queued, Running};
    let fixture = Fixture::new(1);
    fixture.request().await;
    fixture.request().await;
    fixture.wait_for(&[Running, Queued]).await;
    let registry = fixture.home.nook_dir().join("projects.toml");
    let before = std::fs::read(&registry).unwrap();
    let remove = || fixture.scheduler.remove_project(fixture.project.clone());

    let error = remove().await.unwrap_err();

    let Error::ProjectBusy { tasks, pushing } = &error else {
        panic!("{error:?}");
    };
    let ids = tasks.iter().map(|(id, state)| (id.get(), *state));
    assert_eq!(ids.collect::<Vec<_>>(), [(1, Running), (2, Queued)]);
    assert_eq!(*pushing, []);
    assert_eq!(std::fs::read(&registry).unwrap(), before);
    assert_eq!(fixture.states(), [Running, Queued]);

    fixture.open_gate();
    fixture.wait_for(&[Failed; 2]).await;
    remove().await.unwrap();

    let error = fixture.scheduler.tasks(&fixture.project).await.unwrap_err();
    assert!(matches!(error, Error::ProjectNotFound { .. }), "{error:?}");
    let error = remove().await.unwrap_err();
    assert!(matches!(error, Error::ProjectNotFound { .. }), "{error:?}");
    assert_eq!(fixture.states(), [Failed; 2]);
}

/// The agents never end by themselves here, so a request and a removal that
/// both succeed would leave a task running in a project that is gone.
#[tokio::test]
async fn a_project_is_not_removed_while_a_task_is_being_created() {
    for delay in 0..10 {
        let fixture = Fixture::new(1);
        let request = fixture.scheduler.request(
            fixture.project.clone(),
            None,
            None,
            Vec::new(),
            "a prompt".to_owned(),
        );
        let remove = async {
            tokio::time::sleep(Duration::from_millis(delay * 4)).await;
            fixture
                .scheduler
                .remove_project(fixture.project.clone())
                .await
        };

        let (requested, removed) = tokio::join!(request, remove);

        match (requested, removed) {
            (Ok(_), Err(Error::ProjectBusy { .. }))
            | (Err(Error::ProjectNotFound { .. }), Ok(())) => {}
            both => panic!("{both:?}"),
        }
    }
}

/// Interrupting it would end it as Cleaned and leave its worktree behind.
#[tokio::test]
async fn a_task_that_is_queued_for_a_retry_is_not_cancelled_by_an_interruption() {
    use TaskState::{Error as Failed, Queued, Running};
    let fixture = Fixture::new(1);
    let first = fixture.request().await;
    fixture.open_gate();
    fixture.wait_for(&[Failed]).await;
    std::fs::remove_file(fixture.home.path().join("gate")).unwrap();
    fixture.request().await;
    fixture.wait_for(&[Failed, Running]).await;
    let (project, id) = (&fixture.project, first.id);
    let retried = fixture.scheduler.retry(project.clone(), id, None, None);
    assert_eq!(retried.await.unwrap().state, Queued);

    let interrupted = fixture.scheduler.interrupt(project.clone(), id).await;

    let error = interrupted.unwrap_err();
    assert!(matches!(error, Error::NotStoppable { .. }), "{error:?}");
    assert_eq!(fixture.states(), [Queued, Running]);
    let cleaned = fixture.scheduler.clean(project.clone(), id).await.unwrap();
    assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
    assert!(!first.worktree.exists());

    // An agent that still waits would outlive the test.
    fixture.open_gate();
    fixture.wait_for(&[TaskState::Cleaned, Failed]).await;
}
