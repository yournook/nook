//! Three projects with one scheduler. Their agents write their prompt into the file `order` when
//! they start and end once there is a file `go`.
//! Those of the limits, the turns, and the files protect
//! `docs/task-model.md#what-else-holds-a-task-back`.

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use nook_protocol::event::Verdict;
use nook_test_support::{TempHome, TestRepo, system_path, wait_until_exists};
use tokio::time::timeout;

use crate::Error;
use crate::records::hold::Hold;
use crate::records::store::EventStore;
use crate::records::task::TaskState::{NeedsReview, Preparing, Queued, Running};
use crate::records::task::{Task, TaskId};
use crate::repository::project::ProjectName;
use crate::service::scheduler::fixture::{leaves_alone, queue_task, until, while_disk_is_away};
use crate::service::scheduler::{NewTask, Scheduler, Work};
use crate::system::logging::logged;
use crate::system::paths::NookDir;
use crate::system::supervisor::Supervisor;

struct Fixture {
    repos: Vec<TestRepo>,
    scheduler: Scheduler,
    home: TempHome,
}

impl Fixture {
    /// The projects `a`, `b`, and `c`, with two slots each, and `settings` for all of them.
    fn new(settings: &str) -> Self {
        let home = TempHome::new();
        let dir = home.path().display();
        let wait = wait_until_exists(&format!("\"{dir}/go\""));
        let script = format!("echo \"$0\" >> \"{dir}/order\"\n{wait}");
        let mut repos = Vec::new();
        for name in ["a", "b", "c"] {
            let repo = TestRepo::init(home.path().join(name));
            repo.write_nook_toml(&format!(
                "max_parallel = 2\n[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
                 args = [\"-c\", '''{script}''', \"{{prompt}}\"]\n\
                 interactive_args = [\"-c\", '''{script}''', \"{{prompt}}\"]\n\
                 [[gate]]\nname = \"test\"\ncommand = \"true\"\n"
            ));
            repo.commit("initial commit");
            home.register_project(name, repo.path());
            repos.push(repo);
        }
        let nook = NookDir::new(home.nook_dir());
        fs::write(nook.config_file(), settings).unwrap();
        let environment = [("PATH", system_path())].into_iter().collect();
        Self {
            repos,
            scheduler: Scheduler::new(nook, Arc::new(Supervisor::new()), environment),
            home,
        }
    }

    /// Asks for a task whose prompt is `name`, in the project with its first letter.
    async fn request(&self, name: &str) -> Task {
        let work = Work::Prompt(name.to_owned());
        let new = NewTask::new(project_of(name), work);
        answered(self.scheduler.request(new).await.unwrap())
    }

    async fn talk(&self, name: &str) -> Task {
        let work = Work::Conversation(Some(name.to_owned()));
        let new = NewTask::new(project_of(name), work);
        answered(self.scheduler.request(new).await.unwrap())
    }

    /// Lets every agent end.
    fn go(&self) {
        fs::write(self.home.path().join("go"), "").unwrap();
    }

    /// Waits for the end of the task `id` of the project of `name`.
    async fn end_of(&self, name: &str, id: u64) -> Task {
        let project = project_of(name);
        let ended = self.scheduler.wait(&project, TaskId::new(id).unwrap());
        let ended = timeout(Duration::from_secs(60), ended).await;
        ended.expect("the task should end").unwrap()
    }

    /// The prompts of the agents in the order in which they started.
    fn order(&self) -> Vec<String> {
        let order = fs::read_to_string(self.home.path().join("order")).unwrap();
        // Nook adds longer lines to each prompt.
        let names = order.lines().filter(|line| line.len() == 2);
        names.map(str::to_owned).collect()
    }

    /// Why the next task of the project of `name` does not start.
    async fn why(&self, name: &str) -> String {
        let project = project_of(name);
        let tasks = self.scheduler.tasks(&project).await.unwrap();
        let next = self.scheduler.next_of(&project, &tasks).await.unwrap();
        next.expect("a task waits").reason
    }
}

impl Drop for Fixture {
    /// Lets agents that still wait exit, even when the test panics.
    fn drop(&mut self) {
        let _ = fs::write(self.home.path().join("go"), "");
    }
}

/// The `task` that the scheduler returned for a request, as it was when it started. Its agent
/// can run already.
fn answered(mut task: Task) -> Task {
    if task.state == Running {
        task.state = Preparing;
    }
    task
}

fn project_of(name: &str) -> ProjectName {
    name[..1].parse().unwrap()
}

fn at_the_total(limit: usize) -> String {
    let limit = limit.try_into().unwrap();
    Hold::Total { limit }.to_string()
}

#[tokio::test]
async fn the_limit_over_all_projects_holds_and_each_project_gets_its_turn() {
    let fixture = Fixture::new("max_parallel_total = 1\n");
    assert_eq!(fixture.request("a1").await.state, Preparing);
    // Nobody has asked for a task there, so there is no database to make.
    let shared = fixture.scheduler.share_slots(Some(&project_of("a")));
    shared.unwrap();
    let nook = NookDir::new(fixture.home.nook_dir());
    assert!(!nook.database(&project_of("b")).exists());
    for name in ["a2", "a3", "a4", "b1", "b2", "c1"] {
        let task = fixture.request(name).await;
        assert_eq!(task.state, Queued, "{name}");
        assert_eq!(task.reason, format!("waiting because {}", at_the_total(1)));
    }
    assert_eq!(fixture.why("b").await, at_the_total(1));

    fixture.go();
    for (project, last) in [("a", 4), ("b", 2), ("c", 1)] {
        for id in 1..=last {
            fixture.end_of(project, id).await;
        }
    }

    // One at a time, so the order in the file is that of the starts.
    let order = ["a1", "b1", "c1", "a2", "b2", "a3", "a4"];
    assert_eq!(fixture.order(), order);
}

#[tokio::test]
async fn the_tasks_of_all_projects_count_but_no_conversation_does() {
    let fixture = Fixture::new("max_parallel_total = 2\n");
    assert_eq!(fixture.talk("c1").await.state, Preparing);
    assert_eq!(fixture.request("a1").await.state, Preparing);
    assert_eq!(fixture.request("b1").await.state, Preparing);
    assert_eq!(fixture.request("c2").await.state, Queued);
    assert_eq!(fixture.talk("c3").await.state, Preparing);
    fixture.go();
    assert_eq!(fixture.end_of("c", 2).await.state, NeedsReview);
}

#[tokio::test]
async fn without_the_limit_every_project_fills_its_own_slots() {
    let fixture = Fixture::new("");
    for project in ["a", "b", "c"] {
        for state in [Preparing, Preparing, Queued] {
            let task = fixture.request(project).await;
            let tasks = fixture.scheduler.tasks(&project_of(project)).await;
            assert_eq!(task.state, state, "{tasks:#?}");
        }
        assert_eq!(fixture.why(project).await, "all 2 slots are in use");
    }
}

#[tokio::test]
async fn a_project_that_cannot_be_read_does_not_keep_the_others_from_starting() {
    let fixture = Fixture::new("max_parallel_total = 1\n");
    for name in ["a1", "b1", "c1"] {
        fixture.request(name).await;
    }
    let broken = &fixture.repos[1];
    broken.write_nook_toml("max_parallel = 0\n");
    broken.commit("break the settings");
    let (shared, log) = logged(|| fixture.scheduler.share_slots(None));
    shared.unwrap();
    let told = "could not start the queued tasks of the project project=\"b\"";
    assert!(log.contains(told), "{log}");
    fixture.go();
    assert_eq!(fixture.end_of("c", 1).await.state, NeedsReview);
    assert_eq!(fixture.order(), ["a1", "c1"]);
}

#[test]
fn a_project_whose_disk_is_away_gets_no_turn_and_the_others_do() {
    let fixture = Fixture::new("");
    let nook = NookDir::new(fixture.home.nook_dir());
    drop(EventStore::create(&nook, &project_of("b")).unwrap());
    leaves_alone(&nook, &project_of("b"), || {
        fixture.scheduler.share_slots(None).unwrap();
        let of_another = fixture.scheduler.share_slots(Some(&project_of("a")));
        of_another.unwrap();
    });
    // Whoever asks for its tasks to start is told.
    while_disk_is_away(&nook, &project_of("b"), || {
        let shared = fixture.scheduler.share_slots(Some(&project_of("b")));
        assert!(matches!(shared, Err(Error::EventStore { .. })));
    });
}

/// The task 1 of the project `b` is queued, and nothing but the one that tries again starts it.
struct PassedOver {
    fixture: Fixture,
    nook: NookDir,
    project: ProjectName,
}

impl PassedOver {
    fn new() -> Self {
        let fixture = Fixture::new("");
        fixture.go();
        let nook = NookDir::new(fixture.home.nook_dir());
        let project = project_of("b");
        queue_task(&nook, &project);
        Self {
            fixture,
            nook,
            project,
        }
    }

    /// Checks that nothing starts, and returns the log.
    fn nothing_starts(&self) -> String {
        let (shared, log) = logged(|| self.fixture.scheduler.share_slots(None));
        shared.unwrap();
        let store = EventStore::create(&self.nook, &self.project).unwrap();
        assert_eq!(store.task(TaskId::new(1).unwrap()).unwrap().state, Queued);
        log
    }

    /// Checks that the task starts now, and that nothing is tried again after that.
    async fn starts(&self) {
        let scheduler = &self.fixture.scheduler;
        let tries = scheduler.clone().start_passed_over(AT_ONCE);
        let tries = tokio::spawn(tries);
        assert_eq!(self.fixture.end_of("b", 1).await.state, NeedsReview);
        let is_done = || scheduler.0.passed_over.is_empty();
        until("no project is passed over anymore", is_done).await;
        tries.abort();
    }
}

const AT_ONCE: Duration = Duration::from_millis(10);

#[tokio::test]
async fn the_queued_tasks_of_a_project_start_once_its_disk_is_back() {
    let project = project_of("b");
    // Either one that starts tasks of all projects or one that is about this project finds out
    // that the disk is away.
    for own in [None, Some(&project)] {
        let passed_over = PassedOver::new();
        while_disk_is_away(&passed_over.nook, &project, || {
            let shared = passed_over.fixture.scheduler.share_slots(own);
            assert_eq!(shared.is_err(), own.is_some());
        });
        passed_over.starts().await;
    }
}

#[tokio::test]
async fn the_queued_tasks_of_a_project_start_also_if_its_repository_comes_back_after_its_database()
{
    let passed_over = PassedOver::new();
    let repo = passed_over.fixture.repos[1].path();
    let aside = repo.with_file_name("aside");
    fs::rename(repo, &aside).unwrap();
    while_disk_is_away(&passed_over.nook, &passed_over.project, || {
        passed_over.fixture.scheduler.share_slots(None).unwrap();
    });

    // Said once, however often it is tried.
    let logs = [(); 3].map(|()| passed_over.nothing_starts());
    let told = "could not start the queued tasks of the project project=\"b\"";
    assert!(logs[0].contains(told), "{logs:?}");
    assert_eq!(logs[1..], ["", ""]);

    fs::rename(&aside, repo).unwrap();
    passed_over.starts().await;
}

#[tokio::test]
async fn the_queued_tasks_of_a_project_start_once_its_database_takes_their_start() {
    let passed_over = PassedOver::new();
    let database = passed_over.nook.database(&passed_over.project);
    let database = rusqlite::Connection::open(database).unwrap();
    let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON events
                   BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
    database.execute_batch(refuses).unwrap();
    let log = passed_over.nothing_starts();
    assert!(log.contains("refused by the test"), "{log}");

    database.execute_batch("DROP TRIGGER refusal").unwrap();
    passed_over.starts().await;
}

/// Such a request also starts tasks that have waited longer. The request itself does not fail.
#[tokio::test]
async fn a_queued_task_that_could_not_start_with_a_request_starts_later() {
    let passed_over = PassedOver::new();
    let database = passed_over.nook.database(&passed_over.project);
    let database = rusqlite::Connection::open(database).unwrap();
    let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON events WHEN NEW.task_id = 1
                   BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
    database.execute_batch(refuses).unwrap();
    let new = NewTask::new(passed_over.project.clone(), Work::Prompt("b2".to_owned()));
    let requested = passed_over.fixture.scheduler.request_now(new, None);
    assert_eq!(requested.unwrap().id, TaskId::new(2).unwrap());

    database.execute_batch("DROP TRIGGER refusal").unwrap();
    passed_over.starts().await;
}

#[tokio::test]
async fn at_the_limit_of_tasks_in_review_the_next_one_starts_after_a_decision() {
    let fixture = Fixture::new("max_in_review = 1\n");
    fixture.go();
    fixture.request("a1").await;
    fixture.end_of("a", 1).await;
    let next = fixture.request("a2").await;
    assert_eq!(next.state, Queued);
    let why = "task 1 needs review, and max_in_review is 1";
    assert_eq!(next.reason, format!("waiting because {why}"));
    assert_eq!(fixture.why("a").await, why);
    // It counts for each project.
    assert_eq!(fixture.request("b1").await.state, Preparing);

    let (first, approved) = (TaskId::new(1).unwrap(), Verdict::Approved { reason: None });
    let decided = { &fixture.scheduler }.decide(project_of("a"), first, None, approved);
    decided.await.unwrap();
    assert_eq!(fixture.end_of("a", 2).await.state, NeedsReview);
}

#[tokio::test]
async fn a_conversation_about_the_task_in_review_lets_the_next_one_start() {
    let fixture = Fixture::new("max_in_review = 1\n");
    fixture.go();
    fixture.request("a1").await;
    fixture.end_of("a", 1).await;
    assert_eq!(fixture.request("a2").await.state, Queued);
    let talk = { &fixture.scheduler }.start_conversation(project_of("a"), TaskId::new(1).unwrap());
    talk.await.unwrap();
    let store = fixture.scheduler.open_store(&project_of("a")).unwrap();
    let next = store.task(TaskId::new(2).unwrap()).unwrap();
    assert_ne!(next.state, Queued, "{next:?}");
}

#[tokio::test]
async fn the_next_task_is_the_first_one_that_does_not_wait_for_files() {
    let fixture = Fixture::new("");
    let scoped = |scope: &'static str| async {
        let new = NewTask {
            scope: vec![scope.parse().unwrap()],
            ..NewTask::new(project_of("a"), Work::Prompt("a1".to_owned()))
        };
        answered(fixture.scheduler.request(new).await.unwrap()).state
    };
    assert_eq!(scoped("src/**").await, Preparing);
    assert_eq!(scoped("src/**").await, Queued);
    assert_eq!(scoped("docs/**").await, Preparing);
    assert_eq!(scoped("web/**").await, Queued);
    let project = project_of("a");
    let tasks = fixture.scheduler.tasks(&project).await.unwrap();
    let next = fixture.scheduler.next_of(&project, &tasks).await.unwrap();
    let next = next.expect("a task waits");
    assert_eq!(next.task, TaskId::new(4).unwrap());
    assert_eq!(next.reason, "all 2 slots are in use");
}
