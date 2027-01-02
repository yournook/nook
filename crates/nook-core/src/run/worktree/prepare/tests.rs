use std::future::{pending, poll_fn};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::task::Context;
use std::task::Poll::{Pending, Ready};

use nook_protocol::event::{ConfigRecorded, Event, Origin, TaskCreated};
use nook_test_support::{TempHome, TestRepo, system_path};
use tokio::time::{sleep, timeout};

use super::*;
use crate::records::config::event::samples::sample_config;
use crate::records::stop::StoppedBy;
use crate::records::store::Stores;
use crate::records::store::fixture::created;
use crate::system::paths::NookDir;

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

struct Fixture {
    supervisor: Supervisor,
    stores: Stores,
    store: EventStore,
    task: Task,
    project: ProjectName,
    nook: NookDir,
    git_dir: PathBuf,
    logs: PathBuf,
    // The last one, because it removes the files of all others.
    home: TempHome,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("tracked", "x\n").commit("initial commit");
        let worktree = home.path().join("worktree");
        let add = ["worktree", "add", "-q", "-b", "nook/1"];
        repo.git(&[&add[..], &[worktree.to_str().unwrap()]].concat());
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        let stores = Stores::new(nook.clone());
        let mut store = stores.create(&project).unwrap();
        let task = store.create_task(|_| TaskCreated {
            worktree,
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
            nook,
            git_dir: repo.path().join(".git"),
            home,
        }
    }

    /// Nook may merge the task by itself, and the worktree is as it left it.
    async fn merging_by_itself() -> Self {
        let mut fixture = Self::new();
        let config = ConfigRecorded {
            auto_merge: true,
            ..sample_config()
        };
        let config = Event::ConfigRecorded(config);
        fixture.store.record(fixture.task.id, config).unwrap();
        let (place, id) = (fixture.place(), fixture.task.id);
        let mut store = fixture.stores.open(&fixture.project).unwrap();
        files::keep(&mut store, id, Some(&place)).await.unwrap();
        fixture
    }

    fn place(&self) -> FilesAt<'_> {
        FilesAt {
            nook: &self.nook,
            project: &self.project,
            repo: &self.git_dir,
            in_gates: false,
        }
    }

    fn write(&self, name: &str) {
        fs::write(self.task.worktree.join(name), "by hand\n").unwrap();
    }

    /// What a comparison after everything else finds is among it.
    async fn from_others(&self) -> Vec<Origin> {
        let (place, id) = (self.place(), self.task.id);
        let mut store = self.stores.open(&self.project).unwrap();
        files::hold_if_changed(&mut store, id, Some(&place)).await;
        let others = store.task(id).unwrap().others_in_it().to_vec();
        others.into_iter().map(|it| it.origin).collect()
    }

    async fn prepare(&mut self, setup: &str) -> Result<(), String> {
        let config = setup_of(setup);
        let environment = [("PATH", system_path())].into_iter().collect();
        let preparation = Preparation {
            nook: &self.nook,
            task: &self.task,
            project: &self.project,
            repo: &self.task.worktree,
            config: &config,
            earlier: None,
            has_run: false,
            environment: &environment,
            logs: &self.logs,
            place: Some(FilesAt {
                nook: &self.nook,
                project: &self.project,
                repo: &self.git_dir,
                in_gates: false,
            }),
        };
        let ends = prepare(&self.supervisor, &mut self.store, preparation, pending());
        let ended = timeout(DEADLINE, ends).await.expect("it ends");
        ended.map_err(|error| describe(&error))
    }

    /// The setup of now succeeds if there is a file `started` beside the worktree.
    async fn set_up_again(
        &mut self,
        first: &str,
        cancel: impl Future<Output = ()>,
    ) -> Result<(), String> {
        let environment = [("PATH", system_path())].into_iter().collect();
        let preparation = Preparation {
            nook: &self.nook,
            task: &self.task,
            project: &self.project,
            repo: &self.task.worktree,
            config: &setup_of(first),
            earlier: None,
            has_run: true,
            environment: &environment,
            logs: &self.logs,
            place: Some(FilesAt {
                nook: &self.nook,
                project: &self.project,
                repo: &self.git_dir,
                in_gates: false,
            }),
        };
        let now = setup_of("test -e ../started");
        let git = TaskGit::open(&self.task.worktree, self.home.path().join("index")).unwrap();
        let git = Arc::new(git);
        let (supervisor, store) = (&self.supervisor, &mut self.store);
        let ends = set_up_again(supervisor, store, preparation, &git, &now, cancel);
        let ended = timeout(DEADLINE, ends).await.expect("it ends");
        ended.map_err(|error| describe(&error))
    }

    /// The log says it also if the setup is stopped before it does anything.
    fn second_started(&self) -> bool {
        let log = fs::read_to_string(self.logs.join("setup.stdout")).unwrap();
        log.contains("what follows is the setup that a new task gets now")
    }

    fn first_ended(&self) -> impl Fn() -> bool + use<> {
        let store = self.stores.open(&self.project).unwrap();
        let id = self.task.id;
        move || store.history(id).unwrap().placed.is_some()
    }
}

fn setup_of(command: &str) -> config::Worktree {
    config::Worktree {
        base: None,
        setup: Some(command.to_owned()),
        setup_timeout: DEADLINE,
        copy: Vec::new(),
        shared: Vec::new(),
    }
}

fn new_files(names: &[&str]) -> Vec<Origin> {
    vec![Origin::Files {
        names: names.iter().map(ToString::to_string).collect(),
        more: 0,
    }]
}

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

/// Nook waited for the lock of the project until then, and the setup changes files itself.
#[tokio::test]
async fn what_somebody_writes_before_the_first_setup_holds_the_task_and_what_a_setup_does_not() {
    for (is_edited, ends) in [(false, true), (true, true), (true, false)] {
        let mut fixture = Fixture::merging_by_itself().await;
        if is_edited {
            fixture.write("new");
        }
        let setup = format!("echo y > tracked; echo > made; {ends}");
        assert_eq!(fixture.prepare(&setup).await.is_ok(), ends);
        let expected = if is_edited {
            new_files(&["new"])
        } else {
            Vec::new()
        };
        assert_eq!(fixture.from_others().await, expected, "{is_edited} {ends}");
    }
}

/// The project can be stopped for hours before the second one starts.
#[tokio::test]
async fn what_somebody_writes_between_two_setups_holds_the_task() {
    for is_edited in [false, true] {
        let mut fixture = Fixture::merging_by_itself().await;
        let id = fixture.task.id;
        let left = fixture.nook.files_left(&fixture.project, id);
        fixture.store.stop_project(StoppedBy::User, None).unwrap();
        let mut store = fixture.stores.open(&fixture.project).unwrap();
        let started = fixture.home.path().join("started");
        let worktree = fixture.task.worktree.clone();
        let first = format!("rm '{}'; {FAILS}", left.display());
        let start = async {
            // What the first one left is known then.
            let history = || store.history(id).unwrap();
            while history().placed.is_none() || !left.exists() {
                sleep(Duration::from_millis(10)).await;
            }
            if is_edited {
                fs::write(worktree.join("new"), "by hand\n").unwrap();
            }
            fs::write(started, "").unwrap();
            store.start_project().unwrap();
        };
        let (ended, ()) = tokio::join!(fixture.set_up_again(&first, pending()), start);
        assert_eq!(ended, Ok(()));
        let expected = if is_edited {
            new_files(&["new"])
        } else {
            Vec::new()
        };
        assert_eq!(fixture.from_others().await, expected, "{is_edited}");
    }
}
