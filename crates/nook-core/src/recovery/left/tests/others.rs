//! The clones of other projects that an agent could read when its daemon was gone.

use std::cell::Cell;
use std::fs;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command};
use std::time::Duration;

use nook_test_support::{SilentFile, TestRepo, run_until_stopped};
use tokio::task::spawn_blocking;

use super::super::NO_TIME;
use super::Fixture;
use crate::Error;
use crate::event::{Event, ProcessGroupStarted};
use crate::left::group;
use crate::reach::compare::{self, MAY_STILL_RUN};
use crate::reach::{LIMIT, Reached, RepoGiven, ReposGiven};
use crate::recovery::{boot_id, recover};
use crate::spawn;
use crate::task::TaskState;
use crate::transition::Trigger;

const NOT_COMPARED: &str = "it was not compared after the agent had ended";

/// Refuses to record what a comparison found.
const REFUSES: &str = "CREATE TRIGGER refusal BEFORE INSERT ON events
                       WHEN NEW.kind = 'repos_compared'
                       BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";

impl Fixture {
    /// The agent of the task runs and can read the new project `api`, whose repository this
    /// returns too. The daemon kept how that was.
    fn reading() -> (Self, TestRepo) {
        let (mut fixture, api) = Self::about_to_read();
        fixture.record_process();
        (fixture, api)
    }

    /// The same before the agent has started.
    fn about_to_read() -> (Self, TestRepo) {
        let (mut fixture, api) = Self::new_reader();
        fixture.read(&api);
        (fixture, api)
    }

    /// The same before Nook has looked at `api`.
    fn new_reader() -> (Self, TestRepo) {
        let mut fixture = Self::new(false);
        let api = TestRepo::init(fixture.home.path().join("api"));
        api.write("file", "old\n").commit("a commit");
        fixture.home.register_project("api", api.path());
        fixture.start_agent();
        (fixture, api)
    }

    /// Looks at `api` for the agent, and keeps and records that.
    fn read(&mut self, api: &TestRepo) {
        let given = RepoGiven {
            project: Reached {
                name: "api".parse().unwrap(),
                label: "api".to_owned(),
            },
            dir: api.path().to_owned(),
            commit: Some(api.head()),
            branch: Some("main".to_owned()),
            is_changed: false,
        };
        let read = compare::read(&self.nook, vec![given.clone()], LIMIT);
        self.store.keep_others(self.id, &read).unwrap();
        let repos = ReposGiven {
            given: vec![given],
            missing: Vec::new(),
        };
        self.store.record_repos(self.id, repos).unwrap();
    }

    /// The files that changed for each clone that a person has to look at, or why that is not
    /// known.
    fn held_for(&self) -> Vec<String> {
        let changed = self.store.history(self.id).unwrap().others_changed;
        let changed = changed.into_iter().map(|(run, repo)| {
            assert_eq!(run, 1);
            repo.not_compared.unwrap_or(repo.files.join(" "))
        });
        changed.collect()
    }

    fn comparisons(&self) -> usize {
        let events = self.store.events(self.id).unwrap();
        let compared = |event: &Event| matches!(event, Event::ReposCompared(_));
        { events.iter() }.filter(|it| compared(&it.event)).count()
    }

    /// Starts a process as the agent, and records that, with what proves it if it `is_proven`.
    pub(super) async fn record_running_agent(&mut self, is_proven: bool) -> Child {
        let mut agent = Command::new("sh");
        agent.args(["-c", &format!("exec {}", run_until_stopped())]);
        let agent = spawn::spawn_blocking(agent.process_group(0)).unwrap();
        let since = group::started(agent.id()).await;
        let started = ProcessGroupStarted {
            pgid: agent.id(),
            boot_id: boot_id().unwrap(),
            beside: None,
            leader_started: since.filter(|_| is_proven),
            beside_started: None,
            mark: None,
            beside_mark: None,
        };
        self.store.record_process_group(self.id, started).unwrap();
        agent
    }

    /// Does what [`record_kept`](Self::record_kept) does where it may block, as the scheduler does.
    async fn record_kept_later(mut self) -> (Self, Result<bool, Error>) {
        let recorded = spawn_blocking(move || {
            let recorded = self.record_kept();
            (self, recorded)
        });
        recorded.await.unwrap()
    }

    /// Records that the clones are as they were.
    fn compare(&mut self) {
        let id = self.id;
        self.store.record_repos_compared(id, Vec::new()).unwrap();
    }
}

#[test]
fn what_an_agent_changed_in_another_repository_is_found_by_the_next_daemon() {
    let (mut fixture, api) = Fixture::reading();
    api.write("file", "new\n");
    assert_eq!(fixture.settle().to, TaskState::Error);
    assert_eq!(fixture.held_for(), ["file"]);
    assert_eq!(fixture.comparisons(), 1);

    let (mut same, _api) = Fixture::reading();
    same.settle();
    assert_eq!(same.held_for(), [""; 0]);
    assert_eq!(same.comparisons(), 1);
}

/// Somebody waits for the start of Nook, so a disk that does not answer holds it up only once.
#[test]
fn the_tasks_of_one_start_share_the_time_for_the_other_repositories() {
    let (mut fixture, api) = Fixture::new_reader();
    let silent = SilentFile::new(fixture.home.path().join("silent"));
    silent.hold_up(&api);
    fixture.read(&api);
    fixture.record_process();
    fs::write(silent.slow(), "").unwrap();
    api.write("file", "new\n");
    fixture.patience.set(Duration::from_millis(200));
    fixture.settle();
    assert_eq!(
        fixture.held_for(),
        ["it took longer than 200ms to look at it"]
    );
    assert_eq!(fixture.patience.get(), Duration::ZERO);

    // For the next task.
    let (mut fixture, _api) = Fixture::reading();
    fixture.patience.set(Duration::ZERO);
    fixture.settle();
    assert_eq!(fixture.held_for(), [NO_TIME]);
    assert_eq!(fixture.comparisons(), 1);
}

/// A person can have changed it since.
#[test]
fn a_repository_that_was_compared_before_the_daemon_was_gone_is_not_compared_again() {
    let (mut fixture, api) = Fixture::reading();
    fixture.compare();
    api.write("file", "new\n");
    fixture.settle();
    assert_eq!(fixture.held_for(), [""; 0]);
    assert_eq!(fixture.comparisons(), 1);
}

#[test]
fn a_repository_is_not_compared_for_an_agent_that_never_started() {
    let (mut fixture, api) = Fixture::about_to_read();
    api.write("file", "new\n");
    fixture.settle();
    assert_eq!(fixture.held_for(), [""; 0]);
    assert_eq!(fixture.comparisons(), 0);
}

#[test]
fn a_repository_is_unknown_if_nothing_was_kept_or_recorded_about_it() {
    let (mut lost, _api) = Fixture::reading();
    lost.store.forget_refs_read(lost.id).unwrap();
    lost.settle();
    assert_eq!(lost.held_for(), [NOT_COMPARED]);
    assert_eq!(lost.comparisons(), 0);

    // As on a full disk. The task ends all the same, because nobody tries it again.
    let (mut full, _api) = Fixture::reading();
    full.store.conn().execute_batch(REFUSES).unwrap();
    assert_eq!(full.settle().to, TaskState::Error);
    assert_eq!(full.held_for(), [NOT_COMPARED]);
}

/// It could change them right after the look.
#[test]
fn a_repository_is_unknown_while_a_process_of_the_agent_may_still_run() {
    let (mut fixture, api) = Fixture::reading();
    api.write("file", "new\n");
    fixture.settle_while(Some("its process group 7 may still run"));
    assert_eq!(fixture.held_for(), [MAY_STILL_RUN]);
    assert_eq!(fixture.comparisons(), 1);
}

/// The answer can take seconds. What the agent does until then is found all the same.
#[test]
fn whether_the_agent_runs_is_asked_right_before_a_repository_is_compared_and_only_then() {
    for is_compared in [false, true] {
        let (mut fixture, api) = Fixture::reading();
        if is_compared {
            fixture.compare();
        }
        let asked = Cell::new(0);

        fixture.settle_asking(None, || {
            asked.set(asked.get() + 1);
            api.write("file", "new\n");
            false
        });

        assert_eq!(asked.get(), usize::from(!is_compared));
        let held: &[&str] = if is_compared { &[] } else { &["file"] };
        assert_eq!(fixture.held_for(), held);
    }
}

/// Nothing proves that the group is that of the agent, so the next daemon does not stop it.
#[tokio::test]
async fn a_repository_is_unknown_if_the_next_daemon_cannot_stop_what_may_be_the_agent() {
    let (mut fixture, api) = Fixture::about_to_read();
    let mut agent = fixture.record_running_agent(false).await;
    api.write("file", "new\n");
    let recovered = recover(&fixture.nook).await;
    // Before anything can fail, so that nothing is left of the test.
    agent.kill().unwrap();
    agent.wait().unwrap();

    recovered.unwrap();
    assert_eq!(fixture.task().state, TaskState::Error);
    assert_eq!(fixture.held_for(), [MAY_STILL_RUN]);
}

/// The process is still there when this daemon can write to its store again.
#[tokio::test]
async fn a_daemon_whose_store_failed_looks_whether_the_agent_still_runs() {
    for still_runs in [false, true] {
        let (mut fixture, _api) = Fixture::about_to_read();
        let mut agent = fixture.record_running_agent(true).await;
        fixture.keep_end(Trigger::AgentFailed, None);
        if !still_runs {
            agent.kill().unwrap();
            agent.wait().unwrap();
        }
        let (fixture, is_recorded) = fixture.record_kept_later().await;
        // Before anything can fail, so that nothing is left of the test.
        let _ = agent.kill();
        agent.wait().unwrap();

        assert!(is_recorded.unwrap());
        let held: &[&str] = if still_runs { &[MAY_STILL_RUN] } else { &[] };
        assert_eq!(fixture.held_for(), held);
        assert_eq!(fixture.task().reason, "the end");
    }
}

#[tokio::test]
async fn a_daemon_whose_store_failed_compares_the_other_repositories_once_it_works() {
    let (mut fixture, api) = Fixture::reading();
    fixture.keep_end(Trigger::AgentFailed, None);
    api.write("file", "new\n");
    fixture.store.conn().execute_batch(REFUSES).unwrap();
    let (fixture, fails) = fixture.record_kept_later().await;
    let fails = fails.unwrap_err();
    assert!(matches!(fails, Error::EventStore { .. }), "{fails}");
    assert_eq!(fixture.task().state, TaskState::Running);

    let accepts = "DROP TRIGGER refusal";
    fixture.store.conn().execute_batch(accepts).unwrap();
    let (fixture, is_recorded) = fixture.record_kept_later().await;
    assert!(is_recorded.unwrap());
    assert_eq!(fixture.task().state, TaskState::Error);
    assert_eq!(fixture.held_for(), ["file"]);
}

/// Its agent has ended long ago.
#[test]
fn checks_that_begin_again_do_not_compare_the_other_repositories() {
    let (mut fixture, api) = Fixture::reading();
    fixture.compare();
    fixture.change(Trigger::AgentSucceeded);
    fixture.record_result();
    api.write("file", "new\n");
    assert_eq!(fixture.settle().to, TaskState::Verifying);
    assert_eq!(fixture.held_for(), [""; 0]);
    assert_eq!(fixture.comparisons(), 1);
}
