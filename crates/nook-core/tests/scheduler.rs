//! The concurrency limit and the queue, the verdict of a whole task, and what a retry takes from
//! the earlier run. Order and overlap are read from the sequence numbers of the events.

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use nook_core::Error;
use nook_core::records::hold::Limits;
use nook_core::records::store::EventStore;
use nook_core::records::task::{Task, TaskId, TaskState};
use nook_core::records::transition::Trigger;
use nook_core::repository::project::ProjectName;
use nook_core::run::terminal::TerminalSize;
use nook_core::run::worktree::{self, Outcome};
use nook_core::service::scheduler::{NewTask, Scheduler, Work};
use nook_core::system::environment::Environment;
use nook_core::system::paths::NookDir;
use nook_core::system::supervisor::Supervisor;
use nook_protocol::event::{
    BuiltOn, CheckOutcome, CheckResult, CommitRecorded, Event, RecordedEvent, StateChanged,
    TaskCreated, Verdict,
};
use nook_test_support::{
    FakeAgent, Step, TempHome, TestRepo, system_path, wait_until_exists, waiter, write_executable,
};

const LONG: Duration = Duration::from_secs(60);

/// The agents wait until the gate opens and then exit with code 1.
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
        let store = EventStore::create(&nook, &project).unwrap();
        let environment: Environment = [("PATH", system_path())].into_iter().collect();
        let scheduler = Scheduler::new(
            nook,
            Arc::new(Supervisor::with_program(waiter())),
            environment,
        );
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
            .request(NewTask::new(
                self.project.clone(),
                Work::Prompt("a prompt".to_owned()),
            ))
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

    fn let_agent_succeed(&self) {
        self.repo.set_user();
        let _ = FakeAgent::new()
            .write("added", "x\n")
            .write_to(self.home.path());
    }

    fn let_user_talk(&self) {
        let path = self.repo.path().join("nook.toml");
        let text = std::fs::read_to_string(path).unwrap();
        self.repo
            .write_nook_toml(&text.replace("[[gate]]", "interactive_args = []\n[[gate]]"))
            .commit("let the user talk to the agent");
    }

    /// Task 1 as a daemon leaves it that is killed right after it created the worktree: Preparing,
    /// and only where its branch was about to start is recorded.
    fn cut_short(&mut self, agent: &str) -> Task {
        let nook = NookDir::new(self.home.nook_dir());
        let directory = nook.worktrees(&self.project).join("nook-1");
        let created = |id| {
            let reason = "requested".to_owned();
            let branch = format!("nook/{id}");
            let mut created = TaskCreated::new(Trigger::Run, branch, directory, reason).unwrap();
            created.agent = Some(agent.to_owned());
            created.prompt = Some("a prompt".to_owned());
            created
        };
        let task = self.store.create_task(created).unwrap();
        let found = BuiltOn {
            start: self.repo.head(),
            of: Vec::new(),
            from_github: None,
        };
        self.store.record_start_found(task.id, found).unwrap();
        let lock = nook.project_lock(&self.project);
        worktree::create(&lock, self.repo.path(), &task, "main").unwrap();
        task
    }

    fn change_state(&mut self, id: TaskId, triggers: &[Trigger]) {
        for &trigger in triggers {
            let state = self.store.task(id).unwrap().state;
            let change = StateChanged::new(state, trigger, "test".to_owned()).unwrap();
            self.store.change_state(id, change).unwrap();
        }
    }

    async fn retry(&self, id: TaskId) -> Task {
        let retried = self.scheduler.retry(self.project.clone(), id, None, None);
        retried.await.unwrap();
        self.scheduler.wait(&self.project, id).await.unwrap()
    }

    fn last_diff(&self, id: TaskId) -> (String, Vec<String>) {
        let mut events = self.store.events(id).unwrap().into_iter().rev();
        let summary = events
            .find_map(|recorded| match recorded.event {
                Event::DiffSummaryRecorded(summary) => Some(summary),
                _ => None,
            })
            .expect("a diff is recorded");
        let paths = summary.files.into_iter().map(|file| file.path);
        (summary.base_commit, paths.collect())
    }

    fn open_gate(&self) {
        std::fs::write(self.home.path().join("gate"), "").unwrap();
    }

    fn states(&self) -> Vec<TaskState> {
        let tasks = self.store.tasks().unwrap();
        tasks.into_iter().map(|task| task.state).collect()
    }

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

    async fn until(&self, what: &str, is_so: impl Fn() -> bool) {
        let wait = async {
            while !is_so() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        assert!(tokio::time::timeout(LONG, wait).await.is_ok(), "{what}");
    }

    /// The state of a task changes before its run is over, and until then a change of `nook.toml`
    /// can be from the task.
    async fn until_nobody_works(&self) {
        let known = NookDir::new(self.home.nook_dir()).github_base(&self.project);
        let is_watched = || {
            std::fs::read_to_string(&known)
                .unwrap()
                .contains("\"is_watched\":true")
        };
        self.until("nobody works", || !is_watched()).await;
    }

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
    /// Agents that still wait exit, also when the test panics.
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

/// In a large repository, Git writes the files of a worktree for seconds.
#[tokio::test]
async fn an_agent_does_not_wait_for_the_worktree_of_another_task() {
    use TaskState::{Error, Preparing, Running};
    let fixture = Fixture::new(2);
    let file = |name| format!("'{}'", fixture.home.path().join(name).display());
    let (second, gate) = (file("second"), file("gate"));
    // Task 1 has its worktree by then, and still has to look at the refs.
    let setup = wait_until_exists(&second);
    let nook_toml = fixture.repo.path().join("nook.toml");
    let text = std::fs::read_to_string(nook_toml).unwrap();
    let text = format!("{text}[worktree]\nsetup = \"\"\"{setup}\"\"\"\n");
    fixture.repo.write_nook_toml(&text).commit("add a setup");
    let waits = wait_until_exists(&gate);
    let hook = format!("case \"$PWD\" in */nook-2) touch {second}; {waits};; esac");
    let hooks = fixture.home.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    let post_checkout = hooks.join("post-checkout");
    write_executable(&post_checkout, &format!("#!/bin/sh\n{hook}\n"));
    let args = ["config", "core.hooksPath", hooks.to_str().unwrap()];
    fixture.repo.git(&args);

    fixture.request().await;
    fixture.request().await;

    fixture.wait_for(&[Running, Preparing]).await;
    fixture.open_gate();
    fixture.wait_for(&[Error; 2]).await;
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
    let (id, index) = (second.id, nook.task_index(&fixture.project, second.id));
    let cleaned = worktree::clean(&mut fixture.store, &lock, repo, index, id, "main", None);
    let cleaned = cleaned.unwrap();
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

/// The queued task has waited longer than the user who asks for a recheck.
#[tokio::test]
async fn a_queued_task_takes_a_free_slot_before_a_recheck() {
    use TaskState::{Error, Failed, Preparing, Queued, Running};
    let fixture = Fixture::new(1);
    let path = fixture.repo.path().join("nook.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let failing = text.replace("command = \"true\"", "command = \"false\"");
    fixture.repo.write_nook_toml(&failing);
    fixture.repo.commit("fail the checks");
    fixture.let_agent_succeed();
    let checked = fixture.request().await;
    fixture.wait_for(&[Failed]).await;
    let _ = FakeAgent::new()
        .step(Step::WaitForFile(fixture.home.path().join("gate")))
        .exit(1)
        .write_to(fixture.home.path());
    fixture.request().await;
    fixture.request().await;
    fixture.wait_for(&[Failed, Running, Queued]).await;
    fixture
        .repo
        .write_nook_toml(&failing.replace("max_parallel = 1", "max_parallel = 2"));
    fixture.repo.commit("raise the limit");

    let recheck = fixture
        .scheduler
        .recheck(fixture.project.clone(), checked.id, Vec::new());

    assert_eq!(
        recheck.await.unwrap_err().to_string(),
        "all 2 slots are in use, so the task was not rechecked; try again when that has changed"
    );
    let states = fixture.states();
    assert_eq!(states[..2], [Failed, Running]);
    assert!(matches!(states[2], Preparing | Running), "{states:?}");
    fixture.open_gate();
    fixture.wait_for(&[Failed, Error, Error]).await;
}

#[tokio::test]
async fn the_changes_of_a_successful_agent_are_committed_before_the_task_ends() {
    let fixture = Fixture::new(1);
    fixture.repo.set_user();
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
            created: true,
        }]
    );
}

/// No host has a name that ends in `.invalid`, so nothing is sent if Git does push.
#[tokio::test]
async fn the_git_of_an_agent_does_not_push() {
    let fixture = Fixture::new(1);
    fixture.let_agent_succeed();
    let said = fixture.home.path().join("said");
    let agent = format!(
        "#!/bin/sh\ngit push https://nook.invalid/app HEAD 2> '{}'\necho x > added\n",
        said.display()
    );
    write_executable(&fixture.home.path().join("agent.sh"), &agent);

    fixture.request().await;
    fixture.wait_for(&[TaskState::Passed]).await;

    let said = std::fs::read_to_string(said).unwrap();
    assert!(said.contains("An agent cannot push."), "{said}");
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

/// The worktree starts at `develop` and the configuration comes from `main`, so the two recorded
/// commits differ.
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

    let environment: Environment = [("PATH", system_path()), ("EXTRA", "1")]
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
    let limits = Limits::new(NonZeroUsize::MIN);
    for (triggers, end) in cases {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let mut store = EventStore::create(&nook, &"app".parse().unwrap()).unwrap();
        let mut request = || {
            store
                .request_task(&limits, false, &[], &[], |id, trigger, _| {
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
            assert_eq!(store.start_next(&limits).unwrap(), None, "{}", first.state);
            let change = StateChanged::new(first.state, trigger, "test".to_owned()).unwrap();
            first = store.change_state(first.id, change).unwrap();
        }

        assert_eq!(first.state, end);
        let started = store
            .start_next(&limits)
            .unwrap()
            .expect("the slot is free");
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
    let mut store = EventStore::create(&nook, &"app".parse().unwrap()).unwrap();
    let created = |id: TaskId, trigger, _| {
        TaskCreated::new(
            trigger,
            format!("nook/{id}"),
            PathBuf::from(format!("/w/{id}")),
            "requested".to_owned(),
        )
    };
    store
        .create_task(|id| created(id, Trigger::RunAtLimit, None).unwrap())
        .unwrap();

    let limits = Limits::new(NonZeroUsize::MIN);
    let task = store.request_task(&limits, false, &[], &[], created);
    let task = task.unwrap();

    assert_eq!(task.state, TaskState::Queued);
}

#[tokio::test]
async fn a_request_for_an_unknown_project_is_refused() {
    let fixture = Fixture::new(1);

    let error = fixture
        .scheduler
        .request(NewTask::new(
            "other".parse().unwrap(),
            Work::Prompt("a prompt".to_owned()),
        ))
        .await
        .unwrap_err();

    assert!(matches!(error, Error::ProjectNotFound { .. }), "{error:?}");
}

#[tokio::test]
async fn a_queued_task_whose_agent_was_removed_ends_in_an_error_that_names_it() {
    let fixture = Fixture::new(1);
    fixture.request().await;
    let queued = fixture.request().await;
    // What changes before the first one works counts at once.
    fixture
        .wait_for(&[TaskState::Running, TaskState::Queued])
        .await;
    let path = fixture.repo.path().join("nook.toml");
    let config = std::fs::read_to_string(&path).unwrap();
    let renamed = config.replace("name = \"fake\"", "name = \"renamed\"");
    assert_ne!(renamed, config);
    fixture
        .repo
        .write_nook_toml(&renamed)
        .commit("rename the agent");

    fixture.open_gate();
    // The person changed it while a task worked, so they are asked first.
    fixture
        .until("the project is stopped", || {
            fixture.store.stop().unwrap().is_some()
        })
        .await;
    let started = fixture.scheduler.start_project(fixture.project.clone());
    started.await.unwrap();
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

    assert_eq!(
        error.to_string(),
        "the project was not removed, because task 1 is running, task 2 is queued; wait until \
         every task has ended and every push is done, stop an active task with `nook task stop \
         <task-id>`, or cancel one that has not started with `nook task drop <task-id>`"
    );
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

#[tokio::test]
async fn a_project_whose_tasks_cannot_be_looked_up_is_not_removed() {
    let fixture = Fixture::new(1);
    let nook = NookDir::new(fixture.home.nook_dir());
    let database = nook.database(&fixture.project);
    let aside = database.with_extension("aside");
    std::fs::rename(&database, &aside).unwrap();
    std::os::unix::fs::symlink(&database, &database).unwrap();
    let remove = || fixture.scheduler.remove_project(fixture.project.clone());

    let error = remove().await.unwrap_err();

    let error = std::error::Error::source(&error).expect("it says why");
    let error = error.to_string();
    assert!(error.contains(database.to_str().unwrap()), "{error}");
    // The project goes once it is certain that no task of it is active.
    std::fs::rename(&aside, &database).unwrap();
    remove().await.unwrap();
}

/// If a request and a removal both succeeded, a task would run in a project that is gone.
#[tokio::test]
async fn a_project_is_not_removed_while_a_task_is_being_created() {
    for delay in 0..10 {
        let fixture = Fixture::new(1);
        let request = fixture.scheduler.request(NewTask::new(
            fixture.project.clone(),
            Work::Prompt("a prompt".to_owned()),
        ));
        let remove = async {
            tokio::time::sleep(Duration::from_millis(delay * 4)).await;
            fixture
                .scheduler
                .remove_project(fixture.project.clone())
                .await
        };

        let (requested, removed) = tokio::join!(request, remove);

        match (requested, removed) {
            (Ok(_), Err(error)) if error.to_string().contains("because task 1 is ") => {}
            (Err(Error::ProjectNotFound { .. }), Ok(None)) => {}
            both => panic!("{both:?}"),
        }
    }
}

#[tokio::test]
async fn a_refused_drop_does_not_print_control_characters_in_the_name_of_a_file() {
    let fixture = Fixture::new(1);
    std::fs::create_dir(fixture.repo.path().join("target")).unwrap();
    let config = std::fs::read_to_string(fixture.repo.path().join("nook.toml")).unwrap();
    fixture
        .repo
        .write_nook_toml(&format!("{config}[worktree]\nshared = [\"target\"]\n"))
        .commit("share a directory");
    fixture.let_agent_succeed();
    let task = fixture.request().await;
    let id = task.id;
    fixture.scheduler.wait(&fixture.project, id).await.unwrap();
    let target = task.worktree.join("target");
    std::fs::remove_file(&target).unwrap();
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("a\nb\u{1b}[2J"), "x").unwrap();

    let dropped = fixture
        .scheduler
        .drop_task(fixture.project.clone(), id, None);

    let message = dropped.await.unwrap_err().to_string();
    assert!(
        message.ends_with("copy what you need and delete them:\ntarget/a?b?[2J"),
        "{message:?}"
    );
}

/// A refused drop changes nothing, also not the branch. Protects
/// `docs/security-model.md#what-nook-protects`, "Work that no branch has keeps the worktree."
#[tokio::test]
async fn a_task_with_work_that_would_be_lost_or_a_locked_worktree_is_not_dropped() {
    let fixture = Fixture::new(1);
    fixture.let_agent_succeed();
    let task = fixture.request().await;
    let id = task.id;
    let ended = fixture.scheduler.wait(&fixture.project, id).await.unwrap();
    let git = |args: &[&str]| nook_test_support::git(&task.worktree, args);
    let tip = || git(&["rev-parse", &task.branch]);
    let before = tip();
    let write = |name: &str| std::fs::write(task.worktree.join(name), "x").unwrap();
    let drop_task = async || {
        let dropped = fixture
            .scheduler
            .drop_task(fixture.project.clone(), id, None);
        dropped.await.map_err(|error| error.to_string())
    };
    let assert_refused = async |why: &str| {
        write("uncommitted");
        let error = drop_task().await.unwrap_err();
        assert!(error.contains(why), "{error}");
        assert_eq!(tip(), before);
        assert_eq!(fixture.store.task(id).unwrap().state, ended.state);
    };

    git(&["worktree", "lock", "."]);
    assert_refused("it is locked").await;
    git(&["worktree", "unlock", "."]);

    write("staged");
    git(&["add", "staged"]);
    std::fs::remove_file(task.worktree.join("staged")).unwrap();
    assert_refused("changes are only staged there").await;
    git(&["restore", "--staged", "staged"]);

    git(&["switch", "-q", "--detach"]);
    git(&["commit", "-q", "--allow-empty", "-m", "left"]);
    git(&["switch", "-q", &task.branch]);
    assert_refused("was made there without a branch").await;
    git(&["branch", "kept", "HEAD@{1}"]);

    drop_task().await.unwrap();
    assert!(!task.worktree.exists());
    assert_ne!(fixture.repo.git(&["rev-parse", &task.branch]), before);
}

/// An interruption would end it as Cleaned and leave its worktree.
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
    assert_eq!(
        error.to_string(),
        format!("task {id} is queued; it has not started, so cancel it with `nook task drop {id}`")
    );
    assert_eq!(fixture.states(), [Queued, Running]);
    let cleaned = fixture.scheduler.clean(project.clone(), id).await.unwrap();
    assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
    assert!(!first.worktree.exists());

    fixture.open_gate();
    fixture.wait_for(&[TaskState::Cleaned, Failed]).await;
}

#[tokio::test]
async fn a_retry_that_names_no_agent_runs_the_one_of_the_task() {
    let mut fixture = Fixture::new(1);
    let path = fixture.repo.path().join("nook.toml");
    let text = std::fs::read_to_string(path).unwrap();
    let other = text.replace("name = \"fake\"", "name = \"other\"");
    let (_, other) = other.split_once("[[agent]]").unwrap();
    let (other, _) = other.split_once("[[gate]]").unwrap();
    fixture
        .repo
        .write_nook_toml(&format!("{text}[[agent]]{other}"))
        .commit("add an agent that is not the default");
    let id = fixture.cut_short("other").id;
    fixture.change_state(id, &[Trigger::DaemonCrashed]);
    fixture.open_gate();

    fixture.retry(id).await;

    let events = fixture.store.events(id).unwrap().into_iter();
    let agents: Vec<String> = events
        .filter_map(|recorded| match recorded.event {
            Event::AgentPrompted(prompted) => Some(prompted.agent),
            _ => None,
        })
        .collect();
    assert_eq!(agents, ["other"]);
}

/// The worktree is not prepared again, so the copy is still there and must not be committed.
///
/// The first run ends in a failed check, because Failed is recorded after the last comparison of
/// the refs and the Git settings. The Error of an agent comes before it, so that run could take the
/// changes below for its own.
#[tokio::test]
async fn a_retry_keeps_the_settings_that_the_worktree_was_prepared_with() {
    let fixture = Fixture::new(1);
    let path = fixture.repo.path().join("nook.toml");
    let text = std::fs::read_to_string(path)
        .unwrap()
        .replace("command = \"true\"", "command = \"test -e added\"");
    fixture
        .repo
        .write_nook_toml(&format!("{text}[worktree]\ncopy = [\".env\"]\n"))
        .commit("copy a file");
    fixture.repo.write(".env", "A=1\n");
    let _ = FakeAgent::new().write_to(fixture.home.path());
    let task = fixture.request().await;
    fixture.wait_for(&[TaskState::Failed]).await;
    assert!(task.worktree.join(".env").exists());
    fixture.until_nobody_works().await;
    fixture.repo.write_nook_toml(&text);
    fixture
        .repo
        .git(&["commit", "-q", "-a", "-m", "copy nothing"]);
    fixture.let_agent_succeed();

    let ended = fixture.retry(task.id).await;

    assert_eq!(ended.state, TaskState::Passed, "{}", ended.reason);
    assert_eq!(fixture.last_diff(task.id).1, ["added"]);
}

/// The daemon was killed before it recorded the worktree. If the base branch were taken in, the
/// diff would start at its newest commit.
#[tokio::test]
async fn a_retry_uses_a_worktree_whose_base_commit_was_not_recorded() {
    let mut fixture = Fixture::new(1);
    let path = fixture.repo.path().join("nook.toml");
    let text = std::fs::read_to_string(path).unwrap();
    fixture
        .repo
        .write_nook_toml(&format!("{text}[worktree]\ntake_in_base = false\n"))
        .commit("leave the base branch where it is");
    fixture.let_agent_succeed();
    let base_commit = fixture.repo.head();
    let id = fixture.cut_short("fake").id;
    fixture.change_state(id, &[Trigger::DaemonCrashed]);
    fixture.repo.write("unrelated", "x\n").commit("go on");

    let ended = fixture.retry(id).await;

    assert_eq!(ended.state, TaskState::Passed, "{}", ended.reason);
    let paths = vec!["added".to_owned()];
    assert_eq!(fixture.last_diff(id), (base_commit, paths));
}

/// The task would be started if it were taken for one without a worktree.
///
/// A run whose preparation fails never looks at the refs, so removing the worktree right after its
/// Error does not disturb it.
#[tokio::test]
async fn a_retry_is_refused_if_a_worktree_that_was_never_ready_is_gone() {
    let fixture = Fixture::new(1);
    let path = fixture.repo.path().join("nook.toml");
    let text = std::fs::read_to_string(path).unwrap();
    fixture
        .repo
        .write_nook_toml(&format!("{text}[worktree]\nsetup = \"false\"\n"))
        .commit("add a setup that fails");
    let id = fixture.request().await.id;
    let task = fixture.scheduler.wait(&fixture.project, id).await.unwrap();
    let events = fixture.store.events(id).unwrap();
    let has_base_commit = events
        .iter()
        .any(|recorded| matches!(recorded.event, Event::WorktreeCreated(_)));
    assert!(has_base_commit, "{events:?}");
    let was_ready = events.iter().any(|recorded| {
        matches!(&recorded.event, Event::StateChanged(change) if change.to == TaskState::Running)
    });
    assert!(!was_ready, "{events:?}");
    let worktree = task.worktree.to_str().unwrap();
    fixture
        .repo
        .git(&["worktree", "remove", "--force", worktree]);

    let retried = fixture
        .scheduler
        .retry(fixture.project.clone(), id, None, None);
    let error = retried.await.unwrap_err();

    assert_eq!(
        error.to_string(),
        format!(
            "the worktree {} of task {id} is gone, or is no longer a worktree of this repository, so \
             the task cannot run again",
            task.worktree.display()
        )
    );
    assert_eq!(fixture.store.events(id).unwrap(), events);

    // A worktree on a disk that is away is not gone.
    std::os::unix::fs::symlink("nowhere", &task.worktree).unwrap();
    let retried = fixture
        .scheduler
        .retry(fixture.project.clone(), id, None, None);
    let error = retried.await.unwrap_err().to_string();
    let says = format!("the link {worktree} cannot be followed: ");
    assert!(error.starts_with(&says), "{error}");
    assert_eq!(fixture.store.events(id).unwrap(), events);
}

/// Only the end of this task can wake up who waits.
#[tokio::test]
async fn who_waits_for_a_queued_task_learns_that_it_was_closed() {
    use TaskState::{Cleaned, Dropped, Queued, Running};
    for closed in [Cleaned, Dropped] {
        let fixture = Fixture::new(1);
        let project = &fixture.project;
        fixture.request().await;
        let queued = fixture.request().await.id;
        fixture.wait_for(&[Running, Queued]).await;
        let mut waits = Box::pin(fixture.scheduler.wait(project, queued));
        let early = tokio::time::timeout(Duration::from_millis(200), &mut waits).await;
        assert!(early.is_err(), "{early:?}");

        if closed == Cleaned {
            let cleaned = fixture.scheduler.clean(project.clone(), queued).await;
            assert_eq!(cleaned.unwrap().outcome, Outcome::Cancelled);
        } else {
            let dropped = fixture.scheduler.drop_task(project.clone(), queued, None);
            dropped.await.unwrap();
        }

        let ended = tokio::time::timeout(LONG, waits).await;
        let ended = ended.expect("the end is told").unwrap();
        assert_eq!(ended.state, closed);
        assert_eq!(fixture.states(), [Running, closed]);
    }
}

/// Git still lists a worktree whose directory is gone, and a directory can be there that
/// Git does not know. Nobody can say what is behind a link to itself.
#[tokio::test]
async fn a_recheck_is_refused_if_the_worktree_is_only_partly_there() {
    for (is_listed, is_loop) in [(true, false), (false, false), (true, true)] {
        let fixture = Fixture::new(1);
        let path = fixture.repo.path().join("nook.toml");
        let text = std::fs::read_to_string(path).unwrap();
        fixture
            .repo
            .write_nook_toml(&text.replace("\"true\"", "\"false\""))
            .commit("let the gate fail");
        fixture.let_agent_succeed();
        let id = fixture.request().await.id;
        let task = fixture.scheduler.wait(&fixture.project, id).await.unwrap();
        assert_eq!(task.state, TaskState::Failed, "{}", task.reason);
        let moved = task.worktree.with_extension("moved");
        std::fs::rename(&task.worktree, &moved).unwrap();
        if !is_listed {
            fixture.repo.git(&["worktree", "prune"]);
            std::fs::rename(&moved, &task.worktree).unwrap();
        }
        if is_loop {
            std::os::unix::fs::symlink(&task.worktree, &task.worktree).unwrap();
        }

        let project = fixture.project.clone();
        let rechecked = fixture.scheduler.recheck(project, id, Vec::new()).await;

        let error = rechecked.unwrap_err().to_string();
        let worktree = task.worktree.display();
        if is_loop {
            let says = format!("the link {worktree} cannot be followed: ");
            assert!(error.starts_with(&says), "{error}");
        } else {
            let says = format!(
                "the worktree {worktree} of task {id} is gone, or is no longer a worktree of this \
                 repository, so the task cannot run again"
            );
            assert_eq!(error, says, "listed: {is_listed}");
        }
        assert_eq!(fixture.states(), [TaskState::Failed]);
        if !is_listed || is_loop {
            continue;
        }

        std::os::unix::fs::symlink("nowhere", &task.worktree).unwrap();
        let project = fixture.project.clone();
        let rechecked = fixture.scheduler.recheck(project, id, Vec::new()).await;
        let error = rechecked.unwrap_err().to_string();
        let link = task.worktree.display();
        let says = format!("the link {link} cannot be followed: ");
        assert!(error.starts_with(&says), "{error}");
        assert_eq!(fixture.states(), [TaskState::Failed]);
    }
}

#[tokio::test]
async fn a_client_that_attaches_to_a_waiting_task_waits_for_its_session() {
    use TaskState::{Error, Running, Waiting};
    let fixture = Fixture::new(1);
    fixture.let_user_talk();
    // A change of the configuration of Git during the run would need a person.
    fixture.repo.set_user();
    let first = fixture.request().await.id;
    let project = &fixture.project;
    let task = fixture.scheduler.request(NewTask {
        after: vec![first],
        ..NewTask::new(project.clone(), Work::Conversation(None))
    });
    let id = task.await.unwrap().id;
    fixture.wait_for(&[Running, Waiting]).await;
    let size = TerminalSize::DEFAULT;
    let mut client = Box::pin(fixture.scheduler.attach(project.clone(), id, size));
    let early = tokio::time::timeout(Duration::from_millis(200), &mut client).await;
    assert!(early.is_err(), "{early:?}");

    fixture.open_gate();
    fixture.wait_for(&[Error, Waiting]).await;
    fixture.let_agent_succeed();
    let retry = fixture
        .scheduler
        .retry(project.clone(), first, None, None)
        .await;
    retry.unwrap();
    let passed = fixture.scheduler.wait(project, first).await.unwrap();
    assert_eq!(passed.state, TaskState::Passed, "{}", passed.reason);

    let session = tokio::time::timeout(LONG, client).await;
    session.expect("the session starts").unwrap();
}

#[tokio::test]
async fn a_task_starts_once_the_one_that_it_needs_is_approved() {
    use TaskState::{NeedsReview, Passed, Waiting};
    let fixture = Fixture::new(1);
    let _ = FakeAgent::new().write_to(fixture.home.path());
    let first = fixture.request().await.id;
    let after = |after| {
        let work = Work::Prompt("a prompt".to_owned());
        fixture.scheduler.request(NewTask {
            after,
            ..NewTask::new(fixture.project.clone(), work)
        })
    };
    after(vec![first]).await.unwrap();
    fixture.wait_for(&[NeedsReview, Waiting]).await;

    let verdict = Verdict::Approved { reason: None };
    let decided = { &fixture.scheduler }.decide(fixture.project.clone(), first, None, verdict);
    decided.await.unwrap();

    fixture.wait_for(&[Passed, NeedsReview]).await;
}

#[tokio::test]
async fn a_waiting_task_is_cancelled_by_an_interrupt() {
    use TaskState::{Cleaned, Running};
    let fixture = Fixture::new(1);
    let first = fixture.request().await.id;
    let second = fixture.scheduler.request(NewTask {
        after: vec![first, first],
        ..NewTask::new(fixture.project.clone(), Work::Prompt("a prompt".to_owned()))
    });
    let second = second.await.unwrap();
    assert_eq!(second.after, [first]);
    let waits = fixture.scheduler.wait(&fixture.project, second.id);

    let interrupted = { &fixture.scheduler }.interrupt(fixture.project.clone(), second.id);
    interrupted.await.unwrap();

    let ended = waits.await.unwrap();
    assert_eq!(ended.reason, "cancelled by the user while waiting");
    fixture.wait_for(&[Running, Cleaned]).await;
}

#[tokio::test]
async fn a_client_that_attaches_to_a_cancelled_task_does_not_wait_for_a_session() {
    let fixture = Fixture::new(1);
    fixture.let_user_talk();
    let first = fixture.request().await.id;
    let project = &fixture.project;
    let task = fixture.scheduler.request(NewTask {
        after: vec![first],
        ..NewTask::new(project.clone(), Work::Conversation(None))
    });
    let id = task.await.unwrap().id;
    let cleaned = fixture.scheduler.clean(project.clone(), id).await;
    assert_eq!(cleaned.unwrap().outcome, Outcome::Cancelled);

    let size = TerminalSize::DEFAULT;
    let client = fixture.scheduler.attach(project.clone(), id, size);
    let refused = tokio::time::timeout(LONG, client).await;

    let refused = refused.expect("the client is told").err();
    assert_eq!(
        refused.map(|error| error.to_string()).as_deref(),
        Some("task 2 is cleaned; its session has ended")
    );
}

#[tokio::test]
async fn a_new_task_says_why_it_starts_or_waits() {
    use TaskState::{Preparing, Queued, Waiting};
    let fixture = Fixture::new(1);
    fixture.let_user_talk();
    let prompt = || Work::Prompt("a prompt".to_owned());
    let conversation = Work::Conversation(None);
    let needs_no_slot = "a conversation needs no slot";
    let first = TaskId::new(1).unwrap();
    let needs_first = "a task that it needs is not done";
    for (work, after, state, reason) in [
        (prompt(), vec![], Preparing, "a slot was free"),
        (conversation, vec![], Preparing, needs_no_slot),
        (prompt(), vec![], Queued, "waiting for one of 1 slots"),
        (prompt(), vec![first], Waiting, needs_first),
    ] {
        let task = fixture.scheduler.request(NewTask {
            after,
            ..NewTask::new(fixture.project.clone(), work)
        });
        let task = task.await.unwrap();
        assert_eq!((task.state, task.reason.as_str()), (state, reason));
    }
}
