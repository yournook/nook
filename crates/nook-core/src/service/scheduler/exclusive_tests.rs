//! Exclusive checks of the tasks of two projects, which wait for each other.

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use nook_protocol::event::{CheckOutcome, Event};
use nook_test_support::{
    TempHome, TestRepo, git, system_path, wait_until_written, write_executable,
};
use tokio::time::{advance, pause, resume, timeout};

use super::Scheduler;
use crate::records::status::{self, UnfinishedState};
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId, TaskState};
use crate::repository::project::ProjectName;
use crate::run::trial::Watched;
use crate::service::protocol::{Response, TrialProgress};
use crate::service::scheduler::{NewTask, Work};
use crate::system::exclusive::Place;
use crate::system::paths::NookDir;
use crate::system::supervisor::Supervisor;

/// A task, as its project and its ID.
type Key = (&'static str, u64);

/// The projects `app` and `web`. Each has the check `quick` and then the exclusive
/// check `heavy`, which runs until the test lets it exit, and fails with code 9 if
/// another one runs.
///
/// `heavy` leaves nothing behind wherever a signal stops it. It sets its traps before
/// anything else. The shell itself creates `runs` (no child process that a signal could
/// end halfway) and writes its own PID into it, and the trap removes `runs` only if that
/// PID is in it.
///
/// SIGTERM can also come after the shell has forked and before the child has become another
/// program. The child then loses it and goes on, and the shell waits for it until both get
/// SIGKILL. So a `runs` whose owner is gone does not count.
struct Fixture {
    home: TempHome,
    nook: NookDir,
    supervisor: Arc<Supervisor>,
    scheduler: Scheduler,
}

impl Fixture {
    /// `limit` is the timeout of `heavy` in `app`. That in `web` is 60 seconds.
    fn new(limit: &str) -> Self {
        let home = TempHome::new();
        let script = home.path().join("heavy.sh");
        let dir = home.path().display();
        let waits = wait_until_written("\"$code\"");
        write_executable(
            &script,
            &format!(
                "#!/bin/sh\n\
                 runs='{dir}/runs'\n\
                 trap 'exit 1' TERM\n\
                 trap 'read owner 2>/dev/null < \"$runs\" && [ \"$owner\" = $$ ] && rm \"$runs\"' EXIT\n\
                 set -C\n\
                 {{ echo $$ > \"$runs\"; }} 2>/dev/null || {{\n\
                 read owner 2>/dev/null < \"$runs\" || exit 9\n\
                 kill -0 \"$owner\" 2>/dev/null && exit 9\n\
                 echo $$ >| \"$runs\"\n\
                 }}\n\
                 code='{dir}'/$NOOK_PROJECT-$NOOK_TASK_ID\n\
                 {waits}\n\
                 exit \"$(cat \"$code\")\"\n"
            ),
        );
        for (name, limit) in [("app", limit), ("web", "60s")] {
            let repo = TestRepo::init(home.path().join(name));
            repo.write_nook_toml(&format!(
                "max_parallel = 3\n\
                 [[agent]]\nname = \"fake\"\ncommand = \"true\"\nargs = [\"{{prompt}}\"]\n\
                 [[gate]]\nname = \"quick\"\ncommand = \"true\"\n\
                 [[gate]]\nname = \"heavy\"\ncommand = \"{}\"\ntimeout = \"{limit}\"\n\
                 exclusive = true\n",
                script.display()
            ));
            repo.commit("initial commit");
            home.register_project(name, repo.path());
        }
        let nook = NookDir::new(home.nook_dir());
        let (supervisor, scheduler) = daemon(&nook);
        Self {
            home,
            nook,
            supervisor,
            scheduler,
        }
    }

    /// Takes a place in the line, as a check of the task `key` does.
    fn join(&self, (project, id): Key) -> Place {
        let line = &self.scheduler.0.line;
        line.join((project.parse().unwrap(), TaskId::new(id)))
    }

    /// Starts the next task of the project of `key`, which gets the ID of `key`.
    async fn start(&self, key: Key) {
        let (project, id) = named(key);
        let prompt = "a prompt".to_owned();
        let request = self
            .scheduler
            .request(NewTask::new(project, Work::Prompt(prompt)));
        assert_eq!(request.await.unwrap().id, id);
    }

    /// Lets `heavy` of the task `key` exit with `code`.
    fn release(&self, (project, id): Key, code: u8) {
        let file = self.home.path().join(format!("{project}-{id}"));
        fs::write(file, code.to_string()).unwrap();
    }

    fn task(&self, key: Key) -> Task {
        let (project, id) = named(key);
        let store = EventStore::open(&self.nook, &project).unwrap();
        store.task(id).unwrap()
    }

    /// What was recorded about the checks of the task `key`.
    fn checks(&self, key: Key) -> Vec<String> {
        let (project, id) = named(key);
        let store = EventStore::open(&self.nook, &project).unwrap();
        let events = store.events(id).unwrap().into_iter();
        events
            .filter_map(|recorded| match recorded.event {
                Event::CheckWaiting(waiting) => Some(waiting.to_string()),
                Event::CheckStarted(started) => Some(format!("{} starts", started.name)),
                Event::CheckResult(result) => Some(match result.outcome {
                    CheckOutcome::Passed => format!("{} passed", result.name),
                    CheckOutcome::Failed => format!("{} failed", result.name),
                    CheckOutcome::TimedOut => format!("{} timed out", result.name),
                }),
                _ => None,
            })
            .collect()
    }

    /// The checks of the task `key` that have no result.
    fn unfinished(&self, key: Key) -> Vec<(String, UnfinishedState)> {
        let (project, id) = named(key);
        let store = EventStore::open(&self.nook, &project).unwrap();
        let logs = self.nook.task_logs(&project, id);
        let details = status::details(&store, &logs, id).unwrap();
        let checks = details.unfinished_checks.into_iter();
        checks.map(|check| (check.name, check.state)).collect()
    }

    /// Whether the details of the task `key` tell what runs, as `nook status` shows it.
    async fn has_activity(&self, key: Key) -> bool {
        let (project, id) = named(key);
        let details = self.scheduler.task_details(&project, id).await.unwrap();
        details.task.activity.is_some()
    }

    /// Waits until `last` is the last thing that was recorded about the checks of `key`.
    async fn until(&self, key: Key, last: &str) {
        let mut recorded = self.scheduler.0.stores.subscribe();
        let reached = async {
            while self.checks(key).last().is_none_or(|is| is != last) {
                recorded.changed().await.unwrap();
            }
        };
        let in_time = timeout(Duration::from_secs(60), reached).await.is_ok();
        assert!(in_time, "{key:?}, not {last:?}: {:?}", self.checks(key));
    }

    /// The state in which the task `key` ends.
    async fn end(&self, key: Key) -> TaskState {
        let (project, id) = named(key);
        let end = self.scheduler.wait(&project, id);
        let end = timeout(Duration::from_secs(60), end).await;
        end.expect("the task should end").unwrap().state
    }
}

fn daemon(nook: &NookDir) -> (Arc<Supervisor>, Scheduler) {
    let supervisor = Arc::new(Supervisor::new());
    let environment = [("PATH", system_path())].into_iter().collect();
    let scheduler = Scheduler::new(nook.clone(), Arc::clone(&supervisor), environment);
    (supervisor, scheduler)
}

fn named((project, id): Key) -> (ProjectName, TaskId) {
    (project.parse().unwrap(), TaskId::new(id).unwrap())
}

/// What every task here records before `heavy`.
const QUICK: [&str; 2] = ["quick starts", "quick passed"];

#[tokio::test]
async fn exclusive_checks_of_all_projects_run_one_at_a_time_in_the_order_they_came() {
    let fixture = Fixture::new("60s");
    let [first, second, third] = [("app", 1), ("web", 1), ("app", 2)];
    fixture.start(first).await;
    fixture.until(first, "heavy starts").await;
    fixture.start(second).await;
    fixture.until(second, "heavy waits for task 1 of app").await;
    fixture.start(third).await;
    fixture.until(third, "heavy waits for task 1").await;

    // A check that waits does nothing yet.
    assert!(fixture.has_activity(first).await);
    assert!(!fixture.has_activity(second).await);

    // The other check did not wait, and the task is still Verifying.
    for (key, waits) in [
        (second, "heavy waits for task 1 of app"),
        (third, "heavy waits for task 1"),
    ] {
        assert_eq!(fixture.checks(key), [&QUICK[..], &[waits]].concat());
        assert_eq!(fixture.task(key).state, TaskState::Verifying);
    }

    fixture.release(first, 0);
    fixture.until(second, "heavy starts").await;
    fixture.until(third, "heavy waits for task 1 of web").await;
    fixture.release(second, 0);
    fixture.until(third, "heavy starts").await;
    fixture.release(third, 0);
    for key in [first, second, third] {
        assert_eq!(fixture.end(key).await, TaskState::NeedsReview, "{key:?}");
    }
}

const FIRST: Key = ("app", 1);
const SECOND: Key = ("web", 1);

/// Two tasks whose `heavy` waits until the returned place is dropped, the first of them
/// in front. `limit` is the timeout of the first one.
async fn two_that_wait(limit: &str) -> (Fixture, Place) {
    let fixture = Fixture::new(limit);
    let place = fixture.join(("app", 9));
    fixture.start(FIRST).await;
    fixture.until(FIRST, "heavy waits for task 9").await;
    fixture.start(SECOND).await;
    fixture.until(SECOND, "heavy waits for task 9 of app").await;
    (fixture, place)
}

/// Checks that the first of the two ends in `state`, with `last` as the last thing
/// recorded about its checks, and that `heavy` of the second one then runs.
async fn the_next_one_runs(fixture: &Fixture, last: &str, state: TaskState) {
    assert_eq!(fixture.end(FIRST).await, state);
    assert_eq!(fixture.checks(FIRST).last().unwrap(), last);
    fixture.until(SECOND, "heavy starts").await;
    fixture.release(SECOND, 0);
    assert_eq!(fixture.end(SECOND).await, TaskState::NeedsReview);
}

#[tokio::test]
async fn the_next_exclusive_check_runs_after_one_that_failed() {
    let (fixture, place) = two_that_wait("60s").await;
    fixture.release(FIRST, 1);
    drop(place);
    the_next_one_runs(&fixture, "heavy failed", TaskState::Failed).await;
}

#[tokio::test]
async fn the_next_exclusive_check_runs_after_one_that_timed_out() {
    let (fixture, place) = two_that_wait("1s").await;
    drop(place);
    the_next_one_runs(&fixture, "heavy timed out", TaskState::Failed).await;
}

#[tokio::test]
async fn the_next_exclusive_check_runs_after_one_that_was_stopped() {
    let (fixture, place) = two_that_wait("60s").await;
    drop(place);
    fixture.until(FIRST, "heavy starts").await;
    let (project, id) = named(FIRST);
    fixture.scheduler.stop(&project, id).await.unwrap();
    the_next_one_runs(&fixture, "heavy starts", TaskState::Error).await;
}

#[tokio::test]
async fn the_next_exclusive_check_runs_after_one_that_could_not_start() {
    let (fixture, place) = two_that_wait("60s").await;
    // No check starts in a worktree that does not match the commit.
    fs::write(fixture.task(FIRST).worktree.join("new"), "").unwrap();
    drop(place);
    the_next_one_runs(&fixture, "heavy waits for task 9", TaskState::Error).await;
}

/// The messages of `trial` until `last` is told, or until its end.
async fn told(trial: &mut Watched, last: &str) -> Vec<String> {
    let mut told = Vec::new();
    let reached = async {
        while told.last().is_none_or(|is| is != last) {
            let Some(message) = trial.next().await else {
                break;
            };
            told.push(match message {
                Response::Trial(TrialProgress::Waiting { step, waits_for }) => {
                    format!("{step} waits for {waits_for}")
                }
                Response::Trial(TrialProgress::Started { step }) => format!("{step} starts"),
                Response::Trial(TrialProgress::Ended(ended)) => match ended.failure {
                    None => format!("{} passed", ended.step),
                    Some(failure) => format!("{} did not: {}", ended.step, failure.reason),
                },
                Response::Trial(TrialProgress::Over { is_stopped, .. }) => {
                    format!("over, stopped: {is_stopped}")
                }
                other => panic!("{other:?}"),
            });
        }
    };
    let in_time = timeout(Duration::from_secs(60), reached).await.is_ok();
    assert!(in_time, "not {last:?}: {told:?}");
    told
}

/// What every trial here tells before `heavy`.
const QUICK_TRIED: [&str; 2] = ["the gate \"quick\" starts", "the gate \"quick\" passed"];
const HEAVY_STARTS: &str = "the gate \"heavy\" starts";

#[tokio::test]
async fn a_trial_of_the_gates_and_a_task_wait_for_each_other() {
    let fixture = Fixture::new("60s");
    let app = fixture.home.path().join("app");
    let task = ("web", 1);
    let mut trial = fixture.scheduler.try_gates(app.clone()).await.unwrap();
    assert_eq!(
        told(&mut trial, HEAVY_STARTS).await,
        [&QUICK_TRIED[..], &[HEAVY_STARTS]].concat()
    );
    fixture.start(task).await;
    fixture
        .until(task, "heavy waits for the trial of the gates of app")
        .await;

    // Meanwhile, the project gets no second trial and is not removed.
    let error = fixture.scheduler.try_gates(app.clone()).await.unwrap_err();
    assert!(error.to_string().contains("being tried already"), "{error}");
    let (project, _) = named(("app", 1));
    let error = fixture.scheduler.remove_project(project.clone()).await;
    let error = error.unwrap_err().to_string();
    assert!(error.contains("gates are being tried"), "{error}");

    fixture.release(("app", 0), 0);
    let end = "over, stopped: false";
    assert_eq!(
        told(&mut trial, end).await,
        ["the gate \"heavy\" passed", end]
    );
    fixture.until(task, "heavy starts").await;

    // A client that heard the end can start another one, and stop it while it waits.
    let mut trial = fixture.scheduler.try_gates(app).await.unwrap();
    let waits = "the gate \"heavy\" waits for task 1 of web";
    assert_eq!(
        told(&mut trial, waits).await,
        [&QUICK_TRIED[..], &[waits]].concat()
    );
    trial.stop();
    assert_eq!(told(&mut trial, "").await, ["over, stopped: true"]);

    fixture.release(task, 0);
    assert_eq!(fixture.end(task).await, TaskState::NeedsReview);
    assert!(!fixture.nook.trial(&project).root().exists());
    fixture.scheduler.remove_project(project).await.unwrap();
}

#[tokio::test]
async fn the_time_that_a_check_waits_does_not_count_toward_its_limit() {
    let fixture = Fixture::new("60s");
    let place = fixture.join(("web", 9));
    let key = ("app", 1);
    fixture.start(key).await;
    fixture.until(key, "heavy waits for task 9 of web").await;

    pause();
    advance(Duration::from_secs(61)).await;
    resume();
    let waits = [&QUICK[..], &["heavy waits for task 9 of web"]].concat();
    assert_eq!(fixture.checks(key), waits);

    drop(place);
    fixture.release(key, 0);
    assert_eq!(fixture.end(key).await, TaskState::NeedsReview);
}

#[tokio::test]
async fn a_task_that_is_stopped_while_it_waits_never_starts_its_check() {
    let fixture = Fixture::new("60s");
    let [first, second, third] = [("app", 1), ("web", 1), ("app", 2)];
    fixture.start(first).await;
    fixture.until(first, "heavy starts").await;
    fixture.start(second).await;
    fixture.until(second, "heavy waits for task 1 of app").await;
    fixture.start(third).await;
    fixture.until(third, "heavy waits for task 1").await;

    let (project, id) = named(second);
    let stopped = fixture.scheduler.stop(&project, id);
    let stopped = timeout(Duration::from_secs(60), stopped).await;
    let stopped = stopped.expect("the wait should end").unwrap();
    assert_eq!(stopped.state, TaskState::Error);
    assert_eq!(stopped.waiting_check, None);

    // The check that runs goes on, and so does the wait of the other task.
    assert_eq!(fixture.task(first).state, TaskState::Verifying);
    let waits = [&QUICK[..], &["heavy waits for task 1"]].concat();
    assert_eq!(fixture.checks(third), waits);
    fixture.release(first, 0);
    fixture.until(third, "heavy starts").await;
    let waited = [&QUICK[..], &["heavy waits for task 1 of app"]].concat();
    assert_eq!(fixture.checks(second), waited);
    fixture.release(third, 0);
    assert_eq!(fixture.end(third).await, TaskState::NeedsReview);
}

#[tokio::test]
async fn the_names_of_the_gates_stay_those_of_the_run_when_nook_toml_changes() {
    let fixture = Fixture::new("60s");
    let [first, second] = [("app", 1), ("app", 2)];
    let repo = fixture.home.path().join("app");
    let toml = repo.join("nook.toml");
    let before = fs::read_to_string(&toml).unwrap();
    let write = |content: &str| {
        fs::write(&toml, content).unwrap();
        git(&repo, &["commit", "--quiet", "-am", "other gates"]);
    };
    write(&format!(
        "{before}[[gate]]\nname = \"last\"\ncommand = \"true\"\n"
    ));
    fixture.start(first).await;
    fixture.until(first, "heavy starts").await;

    let (agent, _) = before.split_once("[[gate]]").unwrap();
    write(&format!(
        "{agent}[[gate]]\nname = \"other\"\ncommand = \"true\"\n"
    ));
    assert_eq!(
        fixture.unfinished(first),
        [
            ("heavy".to_owned(), UnfinishedState::Running),
            ("last".to_owned(), UnfinishedState::ToCome),
        ]
    );

    // A task that starts now has the new gates.
    fixture.start(second).await;
    assert_eq!(fixture.end(second).await, TaskState::NeedsReview);
    assert_eq!(fixture.checks(second), ["other starts", "other passed"]);

    fixture.release(first, 0);
    assert_eq!(fixture.end(first).await, TaskState::NeedsReview);
    let all = [&QUICK[..], &["heavy starts", "heavy passed"]].concat();
    let all = [&all[..], &["last starts", "last passed"]].concat();
    assert_eq!(fixture.checks(first), all);
    assert_eq!(fixture.unfinished(first), []);
}

#[tokio::test]
async fn after_a_restart_nothing_waits_and_a_recheck_waits_like_any_other_run() {
    let mut fixture = Fixture::new("60s");
    let [first, second] = [("app", 1), ("web", 1)];
    fixture.start(first).await;
    fixture.until(first, "heavy starts").await;
    fixture.start(second).await;
    fixture.until(second, "heavy waits for task 1 of app").await;

    let mut running = fixture.scheduler.close();
    fixture.supervisor.shutdown().await.unwrap();
    let ended = async { while running.join_next().await.is_some() {} };
    timeout(Duration::from_secs(60), ended).await.unwrap();

    let waited = [&QUICK[..], &["heavy waits for task 1 of app"]].concat();
    assert_eq!(fixture.checks(second), waited);
    for key in [first, second] {
        let task = fixture.task(key);
        assert_eq!(task.state, TaskState::Error, "{key:?}");
        assert_eq!(task.waiting_check, None, "{key:?}");
    }

    (fixture.supervisor, fixture.scheduler) = daemon(&fixture.nook);
    let place = fixture.join(("web", 9));
    let (project, id) = named(second);
    fixture
        .scheduler
        .recheck(project, id, Vec::new())
        .await
        .unwrap();
    fixture.until(second, "heavy waits for task 9").await;
    drop(place);
    fixture.until(second, "heavy starts").await;
    fixture.release(second, 0);
    assert_eq!(fixture.end(second).await, TaskState::NeedsReview);
}
