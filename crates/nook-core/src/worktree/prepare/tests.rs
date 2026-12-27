use std::future::{pending, poll_fn};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::task::Context;
use std::task::Poll::{Pending, Ready};

use nook_test_support::{TempHome, TestRepo, system_path};
use tokio::time::{Instant, sleep, timeout};

use super::*;
use crate::event::TaskCreated;
use crate::paths::NookDir;
use crate::retry_stop::with_daemon::MOMENT;
use crate::stop::StoppedBy;
use crate::store::Stores;
use crate::store::fixture::created;

const DEADLINE: Duration = Duration::from_secs(60);

fn ended(end: End) -> Ended {
    Ended {
        end: Ok(end),
        duration: Duration::ZERO,
        daemon_stopping: false,
        stopped: Ok(()),
    }
}

fn exited(code: i32) -> End {
    End::Exited(ExitStatus::from_raw(code << 8))
}

fn judged(ended: Ended) -> Result<SetupEnd, String> {
    judge(ended, Duration::from_secs(1)).map_err(|error| error.to_string())
}

#[test]
fn only_a_setup_that_failed_by_itself_or_took_too_long_lets_another_one_start() {
    let failed = |why: &str| Ok(SetupEnd::Failed(why.to_owned()));
    assert_eq!(judged(ended(exited(0))), Ok(SetupEnd::Succeeded));
    assert_eq!(judged(ended(exited(1))), failed("setup exited with code 1"));
    assert_eq!(
        judged(ended(End::TimedOut)),
        failed("setup timed out after 1s")
    );
    let interrupted = "setup was interrupted by the user".to_owned();
    assert_eq!(judged(ended(End::Interrupted)), Err(interrupted));

    for end in [exited(0), exited(1), End::TimedOut, End::Interrupted] {
        let alive = Ended {
            stopped: Err(Error::other("processes are still alive")),
            ..ended(end)
        };
        assert_eq!(judged(alive), Err("processes are still alive".to_owned()));
    }
    let lost = Ended {
        end: Err(Error::other("could not wait")),
        ..ended(End::TimedOut)
    };
    assert_eq!(judged(lost), Err("could not wait".to_owned()));
    let shutdown = Ended {
        daemon_stopping: true,
        ..ended(exited(1))
    };
    assert_eq!(judged(shutdown), Err("setup exited with code 1".to_owned()));
}

/// A task whose worktree is a repository of its own, in a project with nothing else.
struct Fixture {
    supervisor: Supervisor,
    stores: Stores,
    store: EventStore,
    task: Task,
    project: ProjectName,
    logs: PathBuf,
    // The last one, because it removes the files of all others.
    home: TempHome,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("tracked", "x\n").commit("initial commit");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        let stores = Stores::new(nook.clone());
        let mut store = stores.create(&project).unwrap();
        let task = store.create_task(|_| TaskCreated {
            worktree: repo.path().to_path_buf(),
            ..created("nook/1")
        });
        let task = task.unwrap();
        Self {
            supervisor: Supervisor::new(),
            logs: nook.task_logs(&project, task.id),
            stores,
            store,
            task,
            project,
            home,
        }
    }

    /// Runs `first` as the setup of the worktree, and the setup of now after it, which succeeds
    /// if there is a file `started` beside the worktree.
    async fn set_up_again(
        &mut self,
        first: &str,
        cancel: impl Future<Output = ()>,
    ) -> Result<(), String> {
        let setup = |command: &str| config::Worktree {
            base: None,
            setup: Some(command.to_owned()),
            setup_timeout: DEADLINE,
            copy: Vec::new(),
            shared: Vec::new(),
        };
        let environment = [("PATH", system_path())].into_iter().collect();
        let preparation = Preparation {
            nook: &NookDir::new(self.home.nook_dir()),
            task: &self.task,
            project: &self.project,
            repo: &self.task.worktree,
            config: &setup(first),
            earlier: None,
            has_run: true,
            environment: &environment,
            logs: &self.logs,
        };
        let now = setup("test -e ../started");
        let git = TaskGit::open(&self.task.worktree, self.home.path().join("index")).unwrap();
        let git = Arc::new(git);
        let (supervisor, store) = (&self.supervisor, &mut self.store);
        let ends = set_up_again(supervisor, store, preparation, &git, &now, cancel);
        let ended = timeout(DEADLINE, ends).await.expect("it ends");
        ended.map_err(|error| describe(&error))
    }

    /// The log says so right before it starts, also if it is stopped before it does anything.
    fn second_started(&self) -> bool {
        let log = fs::read_to_string(self.logs.join("setup.stdout")).unwrap();
        log.contains("what follows is the setup that a new task gets now")
    }

    /// Says whether it is recorded what the first setup made, which is so once it has ended.
    fn first_ended(&self) -> impl Fn() -> bool + use<> {
        let store = self.stores.open(&self.project).unwrap();
        let id = self.task.id;
        move || store.history(id).unwrap().placed.is_some()
    }
}

/// Leaves a file that is recorded as made by the setup.
const FAILS: &str = "echo > made; exit 1";

#[tokio::test]
async fn no_other_setup_starts_if_what_the_first_one_made_cannot_be_found_or_recorded() {
    let mut fixture = Fixture::new();
    let without_git = "mv .git ../moved; exit 1";
    let error = fixture.set_up_again(without_git, pending()).await;
    let error = error.unwrap_err();
    assert!(error.starts_with("setup exited with code 1; "), "{error}");
    assert!(!fixture.second_started());

    let mut fixture = Fixture::new();
    let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON events
                   WHEN NEW.kind = 'worktree_prepared'
                   BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
    fixture.store.conn().execute_batch(refuses).unwrap();
    let error = fixture.set_up_again(FAILS, pending()).await;
    let error = error.unwrap_err();
    assert!(error.starts_with("setup exited with code 1; "), "{error}");
    assert!(error.contains("refused by the test"), "{error}");
    assert!(!fixture.second_started());
}

/// Whoever changed the file, nothing is lost.
#[tokio::test]
async fn no_other_setup_starts_if_a_tracked_file_changed_meanwhile_and_it_stays_as_it_is() {
    let mut fixture = Fixture::new();
    let error = fixture.set_up_again("echo y > tracked; exit 1", pending());
    let reason = "setup exited with code 1; files that Git tracks changed while it ran, so put \
                  them back by hand before you retry or drop the task: tracked";
    assert_eq!(error.await, Err(reason.to_owned()));
    assert!(!fixture.second_started());
    let tracked = fs::read_to_string(fixture.task.worktree.join("tracked"));
    assert_eq!(tracked.unwrap(), "y\n");

    // Now it differs from the commit before the first one starts, so that is no change.
    fs::write(fixture.home.path().join("started"), "").unwrap();
    assert_eq!(fixture.set_up_again(FAILS, pending()).await, Ok(()));
}

/// Nothing may ask the future again once it is ready, or else this one panics.
#[tokio::test]
async fn no_other_setup_starts_if_the_user_stops_the_task_after_the_first_one_ended() {
    for (is_stopped, message) in [
        (false, "setup was interrupted by the user"),
        (true, "the setup was interrupted by the user"),
    ] {
        let mut fixture = Fixture::new();
        if is_stopped {
            let stopped = fixture.store.stop_project(StoppedBy::User, None);
            stopped.unwrap();
        }
        let first_ended = fixture.first_ended();
        let cancel = async {
            let ended = |_: &mut Context<'_>| first_ended().then_some(()).map_or(Pending, Ready);
            poll_fn(ended).await;
        };

        let interrupted = fixture.set_up_again(FAILS, cancel).await;

        assert_eq!(interrupted, Err(message.to_owned()));
        assert!(!fixture.second_started());
    }
}

/// The daemon can be about to stop too, see [`crate::retry_stop::with_daemon`].
#[tokio::test(start_paused = true)]
async fn an_automatic_retry_whose_preparation_fails_waits_before_it_ends() {
    for (start, waits) in [
        (Trigger::Retry, Duration::ZERO),
        (Trigger::AutoRetry, MOMENT),
    ] {
        let mut fixture = Fixture::new();
        for trigger in [Trigger::PreparationFailed, start] {
            let change = StateChanged::new(fixture.task.state, trigger, "test".to_owned());
            let changed = fixture.store.change_state(fixture.task.id, change.unwrap());
            fixture.task = changed.unwrap();
        }
        let preparation = Preparation {
            nook: &NookDir::new(fixture.home.nook_dir()),
            task: &fixture.task,
            project: &fixture.project,
            repo: &fixture.task.worktree,
            config: &config::Worktree {
                base: None,
                setup: None,
                setup_timeout: DEADLINE,
                copy: vec!["missing".into()],
                shared: Vec::new(),
            },
            earlier: None,
            has_run: false,
            environment: &Environment::default(),
            logs: &fixture.logs,
        };
        let began = Instant::now();

        let prepared = prepare(
            &fixture.supervisor,
            &mut fixture.store,
            preparation,
            pending(),
        );

        prepared.await.unwrap_err();
        assert_eq!(began.elapsed(), waits, "{start}");
        let state = fixture.store.task(fixture.task.id).unwrap().state;
        assert_eq!(state, TaskState::Error, "{start}");
    }
}

#[tokio::test]
async fn the_other_setup_waits_until_a_stopped_project_is_started() {
    let mut fixture = Fixture::new();
    fixture.store.stop_project(StoppedBy::User, None).unwrap();
    let first_ended = fixture.first_ended();
    let mut store = fixture.stores.open(&fixture.project).unwrap();
    let started = fixture.home.path().join("started");
    let start = async {
        while !first_ended() {
            sleep(Duration::from_millis(10)).await;
        }
        fs::write(started, "").unwrap();
        store.start_project().unwrap();
    };

    let (ended, ()) = tokio::join!(fixture.set_up_again(FAILS, pending()), start);

    assert_eq!(ended, Ok(()));
    assert!(fixture.second_started());
}
