mod others;
mod pulled;

use std::cell::{Cell, LazyCell};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::time::Duration;

use nook_test_support::{TempHome, TestRepo, git, system_path};

use super::{Left, MAX_RESTARTS};
use crate::Error;
use crate::config::Failure;
use crate::event::{
    AgentStarted, BuiltOn, CommitRecorded, DiffSummary, Event, HeardOfRefs, ProcessGroupStarted,
    RefChange, RefsChanged, StateChanged, TaskCreated, Update,
};
use crate::limit_wait::{LimitStep, NoResume};
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::reach::LIMIT;
use crate::recovery::kept::StopOf;
use crate::recovery::{record_kept_end, recover};
use crate::refs::{Snapshot, note};
use crate::store::EventStore;
use crate::task::event::samples::sample_limit;
use crate::task::{Task, TaskId, TaskState};
use crate::task_git::TaskGit;
use crate::transition::Trigger;

const NOT_KNOWN: &str = "daemon stopped unexpectedly";

/// Task 1 of the project `app`, with a worktree, as a daemon left it.
struct Fixture {
    store: EventStore,
    nook: NookDir,
    project: ProjectName,
    id: TaskId,
    worktree: PathBuf,
    /// The commit at which its branch is.
    head: String,
    repo: TestRepo,
    /// How long this start may still look at the clones of other projects.
    patience: Cell<Duration>,
    // The last one, because it removes the files of all others.
    home: TempHome,
}

impl Fixture {
    /// The task is Preparing. The user talks to its agent if it is `interactive`.
    fn new(interactive: bool) -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let head = repo.write("code", "x\n").commit("initial commit");
        // So that a worktree can have settings of its own.
        repo.git(&["config", "extensions.worktreeConfig", "true"]);
        home.register_project("app", repo.path());
        let worktree = home.path().join("worktree");
        let path = worktree.to_str().unwrap();
        repo.git(&["worktree", "add", "-q", "-b", "nook/1", path]);

        let (nook, project) = (NookDir::new(home.nook_dir()), "app".parse().unwrap());
        let mut store = EventStore::create(&nook, &project).unwrap();
        let created = |id| {
            let (branch, why) = (format!("nook/{id}"), "started".to_owned());
            let mut task = TaskCreated::new(Trigger::Run, branch, worktree.clone(), why).unwrap();
            task.agent = Some("fake".to_owned());
            if interactive {
                task.interactive()
            } else {
                task
            }
        };
        let id = store.create_task(created).unwrap().id;
        Self {
            store,
            nook,
            project,
            id,
            worktree,
            head,
            repo,
            patience: Cell::new(LIMIT),
            home,
        }
    }

    /// The agent of the task runs.
    fn running() -> Self {
        let mut fixture = Self::new(false);
        fixture.start_agent();
        fixture
    }

    /// The agent ended, and what it left was committed.
    fn verifying() -> Self {
        let mut fixture = Self::running();
        fixture.change(Trigger::AgentSucceeded);
        fixture.record_result();
        fixture
    }

    fn start_agent(&mut self) {
        self.change(Trigger::PreparationSucceeded);
        let repo = self.repo.path().join(".git");
        let index = self.nook.task_index(&self.project, self.id);
        let git = TaskGit::reopen(self.id, &repo, &self.worktree, index).unwrap();
        let lock = self.nook.project_lock(&self.project);
        Snapshot::take(&mut self.store, self.id, &lock, &repo, &git).unwrap();
    }

    fn record_result(&mut self) {
        let commit = CommitRecorded {
            commit: self.head.clone(),
            created: false,
        };
        let summary = DiffSummary {
            base_commit: self.head.clone(),
            files: Vec::new(),
        };
        let recorded = { &mut self.store }.record_result(self.id, None, (&commit, None), &summary);
        recorded.unwrap();
    }

    fn task(&self) -> Task {
        self.store.task(self.id).unwrap()
    }

    fn change(&mut self, trigger: Trigger) {
        let change = StateChanged::new(self.task().state, trigger, "test".to_owned());
        self.store.change_state(self.id, change.unwrap()).unwrap();
    }

    /// The daemon still kept that the agent ended so.
    fn keep_end(&mut self, trigger: Trigger, failure: Option<Failure>) {
        let end = StateChanged::new(TaskState::Running, trigger, "the end".to_owned());
        let end = end.unwrap().with_failure(failure);
        self.store.keep_end(self.id, &end);
    }

    /// The daemon still kept that the agent stopped at a limit of its plan, whose end is known.
    fn keep_limit(&mut self) {
        let end = StateChanged::new(TaskState::Running, Trigger::AgentFailed, "limit".to_owned());
        let end = end.unwrap().with_usage_limit(Some(sample_limit()));
        self.store.keep_end(self.id, &end.waiting_for_limit(true));
    }

    /// The setup or the agent, or whatever the task runs now, was started before the machine was.
    fn record_process(&mut self) {
        let started = ProcessGroupStarted {
            pgid: 1,
            boot_id: "another boot".to_owned(),
            beside: None,
            leader_started: None,
            beside_started: None,
            mark: None,
            beside_mark: None,
        };
        self.store.record_process_group(self.id, started).unwrap();
    }

    /// The agent changed a setting that its worktree alone has.
    fn change_setting(&self) {
        let args = ["config", "--worktree", "core.hooksPath", "hooks"];
        git(&self.worktree, &args);
    }

    /// Git cannot read the settings anymore.
    fn break_settings(&self) {
        let dir = git(&self.worktree, &["rev-parse", "--git-dir"]);
        fs::write(self.worktree.join(dir).join("config.worktree"), "[broken").unwrap();
    }

    fn settle(&mut self) -> StateChanged {
        self.settle_while(None)
    }

    /// What becomes of the task while `still_runs` may still run.
    fn settle_while(&mut self, still_runs: Option<&str>) -> StateChanged {
        self.settle_asking(still_runs, || still_runs.is_some())
    }

    /// The same if `agent_may_run` says whether that is so of the agent.
    fn settle_asking(
        &mut self,
        still_runs: Option<&str>,
        agent_may_run: impl FnOnce() -> bool,
    ) -> StateChanged {
        let task = self.task();
        let left = Left {
            nook: &self.nook,
            project: &self.project,
            git_dir: &self.repo.path().join(".git"),
            task: &task,
            still_runs: still_runs.map(str::to_owned),
            agent_may_run: LazyCell::new(Box::new(agent_may_run)),
            is_repeated: false,
            patience: &self.patience,
            asks_with: None,
        };
        let settled = left.settle(&mut self.store).unwrap();
        assert_eq!(settled, self.task());
        let events = self.store.events(self.id).unwrap().into_iter().rev();
        let mut changes = events.filter_map(|recorded| match recorded.event {
            Event::StateChanged(change) => Some(change),
            _ => None,
        });
        changes.next().unwrap()
    }

    /// The daemon in which the end could not be recorded tries that again.
    fn record_kept(&mut self) -> Result<bool, Error> {
        let (task, git_dir) = (self.task(), self.repo.path().join(".git"));
        let environment = [("PATH", system_path())].into_iter().collect();
        record_kept_end(
            &self.nook,
            &self.project,
            &git_dir,
            &mut self.store,
            &task,
            &environment,
        )
    }
}

#[test]
fn a_task_that_was_prepared_is_an_error_and_is_not_retried() {
    let ended = Fixture::new(false).settle();
    assert_eq!((ended.to, &*ended.reason), (TaskState::Error, NOT_KNOWN));
    assert_eq!(ended.failure, None);
}

#[test]
fn an_agent_that_was_cut_short_counts_as_failed() {
    let ended = Fixture::running().settle();
    assert_eq!((ended.to, &*ended.reason), (TaskState::Error, NOT_KNOWN));
    assert_eq!(ended.failure, Some(Failure::Agent));
}

#[test]
fn an_agent_that_the_user_talked_to_did_not_fail() {
    let mut talked = Fixture::new(true);
    talked.start_agent();
    let ended = talked.settle();
    assert_eq!((ended.to, &*ended.reason), (TaskState::Error, NOT_KNOWN));
    assert_eq!(ended.failure, None);
}

/// Its conversation was gone, and the next one waits for the start of the project.
#[test]
fn an_agent_failed_also_if_the_next_one_had_not_started_yet() {
    let mut left = Fixture::running();
    left.store.forget_refs_read(left.id).unwrap();
    // A person did that meanwhile.
    left.change_setting();

    let ended = left.settle();

    assert_eq!((ended.to, &*ended.reason), (TaskState::Error, NOT_KNOWN));
    assert_eq!(ended.failure, Some(Failure::Agent));
    let run = left.store.history(left.id).unwrap().runs.pop().unwrap();
    assert_eq!(run.ref_changes, []);
}

#[test]
fn how_an_agent_ended_outlives_the_daemon_that_did_not_record_it() {
    let mut failed = Fixture::running();
    failed.keep_end(Trigger::AgentTimedOut, Some(Failure::Timeout));
    let ended = failed.settle();
    assert_eq!((ended.to, &*ended.reason), (TaskState::Error, "the end"));
    assert_eq!(ended.failure, Some(Failure::Timeout));

    // What it left is not committed, so there is nothing to check.
    let mut finished = Fixture::running();
    finished.keep_end(Trigger::AgentSucceeded, None);
    let ended = finished.settle();
    let after = format!("{NOT_KNOWN} after the agent had finished");
    assert_eq!((ended.to, ended.reason), (TaskState::Error, after));
    assert_eq!(ended.failure, Some(Failure::Agent));
}

#[test]
fn an_automatic_retry_that_only_the_next_daemon_ends_counts_once_if_it_had_failed() {
    for (before, had_failed, stops) in [(4, true, true), (3, true, false), (4, false, false)] {
        let mut left = Fixture::new(false);
        left.change(Trigger::PreparationFailed);
        for _ in 0..before {
            left.change(Trigger::AutoRetry);
            left.change(Trigger::PreparationFailed);
        }
        left.change(Trigger::AutoRetry);
        left.start_agent();
        if had_failed {
            left.keep_end(Trigger::AgentFailed, Some(Failure::Agent));
        }

        let ended = left.settle();

        assert_eq!(ended.failure, Some(Failure::Agent));
        let stop = left.store.retry_stop().unwrap();
        assert_eq!(stop.is_some(), stops, "{before} {had_failed}");
    }
}

#[test]
fn a_daemon_whose_store_failed_records_later_how_a_step_ended_but_no_success() {
    // Nothing is known, or nothing went on after the agent.
    let mut finished = Fixture::running();
    finished.keep_end(Trigger::AgentSucceeded, None);
    for mut fixture in [Fixture::running(), finished] {
        assert!(!fixture.record_kept().unwrap());
        assert_eq!(fixture.task().state, TaskState::Running);
    }

    let mut limited = Fixture::running();
    let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON refs_read
                   BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
    limited.store.conn().execute_batch(refuses).unwrap();
    limited.keep_limit();
    // It is not even tried before the next daemon would know it too.
    let fails = limited.record_kept().unwrap_err();
    assert!(matches!(fails, Error::EventStore { .. }), "{fails}");
    assert_eq!(limited.task().state, TaskState::Running);
    let accepts = "DROP TRIGGER refusal";
    limited.store.conn().execute_batch(accepts).unwrap();
    assert!(limited.record_kept().unwrap());
    let task = limited.task();
    assert_eq!((task.state, &*task.reason), (TaskState::Error, "limit"));
    assert!(task.next_start().is_some());
}

/// The store fails only once the comparison has found something to record.
#[tokio::test]
async fn a_store_that_fails_during_the_comparison_ends_the_wait_for_a_limit_only_in_the_next_daemon()
 {
    let limited = || {
        let mut fixture = Fixture::running();
        fixture.keep_limit();
        // Nothing that a person has to look at before the task goes on.
        fixture.repo.git(&["branch", "other"]);
        let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON events
                       WHEN NEW.kind = 'refs_changed'
                       BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
        fixture.store.conn().execute_batch(refuses).unwrap();
        fixture
    };

    let mut again = limited();
    for _ in 0..2 {
        let fails = again.record_kept().unwrap_err();
        assert!(matches!(fails, Error::EventStore { .. }), "{fails}");
        assert_eq!(again.task().state, TaskState::Running);
    }
    let accepts = "DROP TRIGGER refusal";
    again.store.conn().execute_batch(accepts).unwrap();
    assert!(again.record_kept().unwrap());
    let task = again.task();
    assert_eq!((task.state, &*task.reason), (TaskState::Error, "limit"));
    assert!(task.next_start().is_some());
    let run = again.store.history(again.id).unwrap().runs.pop().unwrap();
    assert_eq!(run.ref_changes.len(), 1, "{run:?}");

    // Nobody would try it once more there, and the task must not stay active.
    let next = limited();
    recover(&next.nook).await.unwrap();
    let ended = next.task();
    let why = "limit; could not find out whether Git settings changed: ";
    assert!(ended.reason.starts_with(why), "{}", ended.reason);
    assert_eq!((ended.state, ended.next_start()), (TaskState::Error, None));
}

#[test]
fn what_somebody_stopped_ends_and_says_who_it_was() {
    const BY_USER: &str = "the task was interrupted by the user";
    for (by, why) in [
        (StopOf::User, BY_USER),
        (StopOf::Daemon, "the daemon was stopped"),
    ] {
        let mut finished = Fixture::running();
        finished.keep_end(Trigger::AgentSucceeded, None);
        let after = format!("{why} after the agent had finished");
        for (mut fixture, reason) in [
            (Fixture::new(false), why),
            (Fixture::running(), why),
            (Fixture::verifying(), why),
            (finished, &*after),
        ] {
            fixture.store.keep_stop(by, |_| true);
            let ended = fixture.settle();
            assert_eq!((ended.to, &*ended.reason), (TaskState::Error, reason));
            assert_eq!(ended.failure, None);
            assert_eq!(ended.interrupted, by == StopOf::User);
        }
    }
}

/// This daemon still knows of the stop. If it did not heed it, the checks would run again, be stopped, and
/// so on, until they had no restart left (#665).
#[test]
fn a_stop_that_could_not_be_kept_ends_the_task_too() {
    for by in [StopOf::User, StopOf::Daemon] {
        let mut fixture = Fixture::verifying();
        let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON refs_read
                       BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
        fixture.store.conn().execute_batch(refuses).unwrap();
        fixture.store.keep_stop(by, |_| true);
        assert_eq!(fixture.store.kept(fixture.id).unwrap().stopped, None);

        let ended = fixture.settle();

        assert_eq!(ended.to, TaskState::Error, "{by:?}");
        assert_eq!(ended.interrupted, by == StopOf::User);
        assert_eq!(ended.failure, None);
    }
}

/// The user stopped only the conversation, and the daemon was gone before it recorded the end.
#[test]
fn checks_that_the_daemon_stopped_say_so_after_a_conversation_that_the_user_stopped() {
    for stops in [
        [StopOf::User, StopOf::Daemon],
        [StopOf::Daemon, StopOf::User],
    ] {
        let mut fixture = Fixture::verifying();
        for by in stops {
            fixture.store.keep_stop(by, |_| true);
        }
        fixture.store.forget_stop_of_user(fixture.id);

        let ended = fixture.settle();

        let says = (ended.to, &*ended.reason);
        assert_eq!(says, (TaskState::Error, "the daemon was stopped"));
        assert!(!ended.interrupted, "{stops:?}");
    }
}

#[test]
fn an_end_that_is_known_wins_over_a_stop_but_what_the_user_stopped_is_not_retried() {
    let failed = |by| {
        let mut fixture = Fixture::running();
        fixture.keep_end(Trigger::AgentFailed, Some(Failure::Agent));
        fixture.store.keep_stop(by, |_| true);
        fixture.settle()
    };
    let ended = failed(StopOf::Daemon);
    assert_eq!(&*ended.reason, "the end");
    assert_eq!(ended.failure, Some(Failure::Agent));
    let ended = failed(StopOf::User);
    assert_eq!(&*ended.reason, "the end; the user stopped the task");
    assert_eq!(ended.failure, None);

    // One that is no failure needs no other words.
    let mut fixture = Fixture::running();
    fixture.keep_end(Trigger::Interrupted, None);
    fixture.store.keep_stop(StopOf::User, |_| true);
    assert_eq!(fixture.settle().reason, "the end");

    let mut fixture = Fixture::verifying();
    let why = "a check was interrupted".to_owned();
    let end = StateChanged::new(TaskState::Verifying, Trigger::Interrupted, why).unwrap();
    fixture.store.keep_end(fixture.id, &end);
    fixture.store.keep_stop(StopOf::Daemon, |_| true);
    assert_eq!(fixture.settle().reason, end.reason);

    // Neither hides a changed setting.
    let mut fixture = Fixture::verifying();
    fixture.store.keep_stop(StopOf::Daemon, |_| true);
    fixture.change_setting();
    let says = "refs or Git settings outside the task branch changed while the task ran: ";
    let ended = fixture.settle();
    assert!(ended.reason.starts_with(says), "{}", ended.reason);
}

#[test]
fn an_agent_whose_settings_cannot_be_compared_is_not_retried_and_says_why() {
    let why = "the end; could not find out whether Git settings changed: ";
    let failed = || {
        let mut fixture = Fixture::running();
        fixture.keep_end(Trigger::AgentFailed, Some(Failure::Agent));
        fixture
    };
    let mut broken = failed();
    broken.break_settings();
    let mut gone = failed();
    fs::remove_dir_all(&gone.worktree).unwrap();

    for fixture in [&mut broken, &mut gone] {
        let ended = fixture.settle();
        assert_eq!(ended.to, TaskState::Error);
        assert!(ended.reason.starts_with(why), "{}", ended.reason);
        assert_eq!(ended.failure, None);
    }

    let ended = failed().settle_while(Some("something runs"));
    assert_eq!(ended.reason, "the end; something runs");
    assert_eq!(ended.failure, None);

    // Nor is what the user stopped, whatever Nook can find out.
    let mut stopped = failed();
    stopped.store.keep_stop(StopOf::User, |_| true);
    stopped.break_settings();
    let ended = stopped.settle();
    assert_eq!(ended.reason, "the end; the user stopped the task");
    assert!(ended.interrupted);

    // It is not retried anyway, so there is nothing to explain.
    let mut fixture = Fixture::running();
    fixture.keep_end(Trigger::AgentFailed, None);
    fixture.break_settings();
    assert_eq!(fixture.settle().reason, "the end");
}

#[test]
fn a_task_at_a_limit_waits_for_its_end_unless_the_user_stopped_it() {
    let settled = |by: Option<StopOf>| {
        let mut fixture = Fixture::running();
        fixture.keep_limit();
        if let Some(by) = by {
            fixture.store.keep_stop(by, |_| true);
        }
        let ended = fixture.settle();
        let task = fixture.task();
        // Every dialog still says that the limit is reached.
        assert_eq!(task.stopped_at_limit.unwrap().limit, sample_limit());
        assert_eq!(task.no_resume(), None);
        (ended.reason, task.next_start().is_some())
    };
    assert_eq!(settled(None), ("limit".to_owned(), true));
    assert_eq!(settled(Some(StopOf::Daemon)), ("limit".to_owned(), true));
    let stopped = "limit; the user stopped the task".to_owned();
    assert_eq!(settled(Some(StopOf::User)), (stopped, false));
}

#[test]
fn a_task_at_a_limit_waits_for_a_person_if_something_may_be_wrong_with_its_worktree() {
    let mut broken = Fixture::running();
    broken.keep_limit();
    broken.break_settings();
    let ended = broken.settle();
    let why = "limit; could not find out whether Git settings changed: ";
    assert!(ended.reason.starts_with(why), "{}", ended.reason);
    assert_eq!(broken.task().next_start(), None);

    let mut runs = Fixture::running();
    runs.keep_limit();
    let ended = runs.settle_while(Some("something runs"));
    assert_eq!(ended.reason, "limit; something runs");
    assert_eq!(runs.task().next_start(), None);

    let mut changed = Fixture::running();
    changed.keep_limit();
    changed.change_setting();
    assert_eq!(changed.settle().reason, "limit");
    let task = changed.task();
    assert_eq!(task.next_start(), None);
    assert_eq!(task.no_resume(), Some(NoResume::SettingsChanged));
}

/// Nook has begun the resume after a limit, and the task is in `state`. Its agent has not started.
fn resuming(state: TaskState) -> Fixture {
    let mut left = Fixture::running();
    // That of the run before.
    left.record_process();
    left.keep_limit();
    left.settle();
    left.change(Trigger::ConditionMet);
    // Its setup.
    left.record_process();
    if state == TaskState::Running {
        left.start_agent();
    }
    assert_eq!(left.task().state, state);
    left
}

const BEFORE_THE_AGENT: [TaskState; 2] = [TaskState::Preparing, TaskState::Running];

#[test]
fn a_resume_that_never_came_to_its_agent_is_tried_again() {
    for state in BEFORE_THE_AGENT {
        let mut left = resuming(state);
        let ended = left.settle();
        assert_eq!((ended.to, &*ended.reason), (TaskState::Error, NOT_KNOWN));
        // It is no failure of the agent, so it uses up no automatic retry.
        assert_eq!(ended.failure, None);
        assert!(left.task().next_start().is_some(), "{state}");

        // A daemon that stops in order does not want to end the task either.
        let mut stopped = resuming(state);
        stopped.store.keep_stop(StopOf::Daemon, |_| true);
        assert_eq!(stopped.settle().reason, "the daemon was stopped");
        assert!(stopped.task().next_start().is_some(), "{state}");
    }

    // That it could not start was still kept, and not yet recorded.
    let mut failed = resuming(TaskState::Running);
    failed.keep_end(Trigger::AgentFailed, None);
    assert_eq!(failed.settle().reason, "the end");
    assert!(failed.task().next_start().is_some());
}

#[test]
fn a_resume_that_a_person_stopped_before_its_agent_started_is_not_tried_again() {
    const BY_USER: &str = "the task was interrupted by the user";
    for state in BEFORE_THE_AGENT {
        let mut left = resuming(state);
        left.store.keep_stop(StopOf::User, |_| true);
        let ended = left.settle();
        assert_eq!((&*ended.reason, ended.interrupted), (BY_USER, true));
        assert_eq!(left.task().next_start(), None, "{state}");
    }

    let mut failed = resuming(TaskState::Running);
    failed.keep_end(Trigger::AgentFailed, None);
    failed.store.keep_stop(StopOf::User, |_| true);
    let ended = failed.settle();
    assert_eq!(ended.reason, "the end; the user stopped the task");
    assert_eq!(failed.task().next_start(), None);
}

#[test]
fn a_resume_waits_for_a_person_if_nook_cannot_know_that_another_one_is_safe() {
    for state in BEFORE_THE_AGENT {
        let mut runs = resuming(state);
        let ended = runs.settle_while(Some("something runs"));
        assert_eq!(ended.reason, format!("{NOT_KNOWN}; something runs"));
        assert_eq!(runs.task().next_start(), None, "{state}");

        // A person can have stopped it.
        let mut unknown = resuming(state);
        unknown.store.keep_stop(StopOf::User, |_| true);
        let spoil = "UPDATE refs_read SET data = 'not JSON'";
        unknown.store.conn().execute_batch(spoil).unwrap();
        let ended = unknown.settle();
        let says = format!("{NOT_KNOWN}; could not find out whether Git settings changed: ");
        assert!(ended.reason.starts_with(&says), "{}", ended.reason);
        assert_eq!(unknown.task().next_start(), None, "{state}");
    }
}

/// Its group is recorded while the command still waits, and the end of the daemon ends that.
#[test]
fn a_resume_whose_daemon_died_before_the_command_of_the_agent_ran_is_tried_again() {
    let mut left = resuming(TaskState::Running);
    left.record_process();
    let ended = left.settle();
    assert_eq!((ended.failure, &*ended.reason), (None, NOT_KNOWN));
    assert!(left.task().next_start().is_some());
}

/// The store can have failed just when the agent began.
#[test]
fn an_agent_whose_end_says_that_it_ran_counts_as_started_also_if_that_was_not_recorded() {
    let mut failed = resuming(TaskState::Running);
    failed.keep_end(Trigger::AgentFailed, Some(Failure::Agent));
    let ended = failed.settle();
    assert_eq!(
        (ended.failure, ended.limit_step),
        (Some(Failure::Agent), None)
    );

    let mut succeeded = resuming(TaskState::Running);
    succeeded.keep_end(Trigger::AgentSucceeded, None);
    let ended = succeeded.settle();
    assert_eq!(
        (ended.failure, ended.limit_step),
        (Some(Failure::Agent), None)
    );

    // It waits because of what this agent said, and not because of the limit before.
    let mut limited = resuming(TaskState::Running);
    limited.keep_limit();
    assert_eq!(limited.settle().limit_step, Some(LimitStep::Waits));
}

#[test]
fn only_a_resume_after_a_limit_whose_agent_never_started_is_tried_again() {
    // The agent started, so it failed like any other.
    let mut ran = resuming(TaskState::Running);
    ran.record_process();
    let started = AgentStarted { pgid: 1 };
    ran.store.record_agent_started(ran.id, started).unwrap();
    let ended = ran.settle();
    assert_eq!(ended.failure, Some(Failure::Agent));
    assert_eq!(ran.task().next_start(), None);

    // A person began this one.
    let mut resumed = Fixture::running();
    resumed.keep_limit();
    resumed.settle();
    resumed.change(Trigger::Resume);
    let ended = resumed.settle();
    assert_eq!((&*ended.reason, ended.limit_step), (NOT_KNOWN, None));
    assert_eq!(resumed.task().next_start(), None);
}

#[test]
fn a_setting_that_the_agent_changed_is_found() {
    let mut fixture = Fixture::running();
    fixture.change_setting();
    // It could be compared, so the reason says nothing about that.
    let ended = fixture.settle();
    assert_eq!(
        (&*ended.reason, ended.failure),
        (NOT_KNOWN, Some(Failure::Agent))
    );
    let run = fixture.store.history(fixture.id).unwrap().runs.pop();
    let changes = run.unwrap().ref_changes.into_iter();
    let names: Vec<_> = changes
        .flat_map(|changed| changed.changes)
        .map(|change| change.name)
        .collect();
    assert_eq!(names, ["worktree config core.hookspath"]);

    let mut fixture = Fixture::verifying();
    fixture.change_setting();
    let ended = fixture.settle();
    assert_eq!(ended.to, TaskState::Error);
    let says = "refs or Git settings outside the task branch changed while the task ran: ";
    assert!(ended.reason.starts_with(says), "{}", ended.reason);
}

/// Fewer files are in the worktree with other patterns, and the checks do not see the rest.
#[test]
fn patterns_of_a_sparse_checkout_that_the_agent_changed_are_found() {
    let mut fixture = Fixture::new(false);
    let sparse = ["sparse-checkout", "set", "--no-cone", "/*"];
    git(&fixture.worktree, &sparse);
    fixture.start_agent();
    let sparse = ["sparse-checkout", "set", "--no-cone", "/*", "!/code"];
    git(&fixture.worktree, &sparse);
    fixture.settle();
    let run = fixture.store.history(fixture.id).unwrap().runs.pop();
    let changes = run.unwrap().ref_changes.into_iter();
    let changes: Vec<_> = changes.flat_map(|changed| changed.changes).collect();
    let names: Vec<_> = changes.iter().map(|change| &*change.name).collect();
    assert_eq!(names, ["info/sparse-checkout"]);
}

#[test]
fn only_a_pull_that_the_remote_confirmed_in_this_run_needs_nobody() {
    for confirmed in [true, false] {
        let mut fixture = Fixture::running();
        let old = fixture.head.clone();
        let new = fixture.repo.write("code", "y\n").commit("pulled");
        let branch = fixture.repo.git(&["symbolic-ref", "HEAD"]);
        let moved = RefChange {
            name: branch,
            old: Some(old),
            new: Some(if confirmed { new } else { "another".to_owned() }),
        };
        let asked = RefsChanged {
            changes: Vec::new(),
            pulled: vec![moved],
            heard: HeardOfRefs::NoChange,
        };
        note(&mut fixture.store, fixture.id, asked).unwrap();
        // How the agent ended says nothing about the checks.
        fixture.keep_end(Trigger::AgentSucceeded, None);
        fixture.change(Trigger::AgentSucceeded);
        fixture.record_result();

        assert_eq!(fixture.settle().to, TaskState::Verifying);

        let run = fixture.store.history(fixture.id).unwrap().runs.pop();
        let found = run.unwrap().ref_changes.into_iter();
        let changed = found.map(|found| found.changes.len()).collect::<Vec<_>>();
        let expected: &[usize] = if confirmed { &[0] } else { &[0, 1] };
        assert_eq!(changed, expected);
    }
}

#[test]
fn the_checks_of_a_run_begin_again_only_so_often() {
    let mut fixture = Fixture::verifying();
    for number in 1..=MAX_RESTARTS {
        let restarted = fixture.settle();
        let reason = format!(
            "{NOT_KNOWN}, so the checks run again on the same commit ({number} of {MAX_RESTARTS})"
        );
        assert_eq!(
            (restarted.to, restarted.reason),
            (TaskState::Verifying, reason)
        );
    }

    let ended = fixture.settle();
    let reason = format!("{NOT_KNOWN}; its checks have begun again {MAX_RESTARTS} times already");
    assert_eq!((ended.to, ended.reason), (TaskState::Error, reason));
    assert_eq!(ended.failure, None);

    // The user looked at it, and asks for another run.
    fixture.change(Trigger::Recheck);
    assert_eq!(fixture.settle().to, TaskState::Verifying);
}

#[test]
fn checks_that_cannot_run_as_they_were_end_the_task_and_say_why() {
    let mut no_commit = Fixture::running();
    no_commit.change(Trigger::AgentSucceeded);

    let mut moved = Fixture::verifying();
    let args = ["commit", "-q", "--allow-empty", "-m", "another"];
    git(&moved.worktree, &args);
    let now = git(&moved.worktree, &["rev-parse", "HEAD"]);
    let points = format!(
        "the branch \"nook/1\" of task 1 points to {now}, but the commit that was checked is {}, \
         so the task was not checked again",
        moved.head
    );

    let mut no_branch = Fixture::verifying();
    let args = ["update-ref", "-d", "refs/heads/nook/1"];
    no_branch.repo.git(&args);

    // The branch still names it.
    let mut no_object = Fixture::verifying();
    let args = ["commit", "-q", "--allow-empty", "-m", "another"];
    git(&no_object.worktree, &args);
    no_object.head = git(&no_object.worktree, &["rev-parse", "HEAD"]);
    no_object.record_result();
    let (dir, file) = no_object.head.split_at(2);
    let object = format!(".git/objects/{dir}/{file}");
    fs::remove_file(no_object.repo.path().join(object)).unwrap();

    let head = &no_branch.head;
    let no_branch_says = format!("the branch \"nook/1\" or its commit {head} is gone");
    let no_object_says = "the branch \"nook/1\" is there, but Git cannot read its commit";

    let mut elsewhere = Fixture::verifying();
    git(&elsewhere.worktree, &["checkout", "-q", "--detach"]);

    let mut broken = Fixture::verifying();
    broken.break_settings();

    let mut update = Fixture::verifying();
    update.change(Trigger::ChecksPassed);
    update.change(Trigger::Update);
    let head = || update.head.clone();
    let prepared = Update {
        commit: head(),
        built_on: BuiltOn {
            start: head(),
            of: Vec::new(),
            from_github: None,
        },
        merged: head(),
        base: None,
    };
    let prepared = Event::UpdatePrepared(Box::new(prepared));
    update.store.record(update.id, prepared).unwrap();

    for (fixture, why) in [
        (&mut no_commit, "task 1 has no recorded commit"),
        (&mut moved, &*points),
        (&mut no_branch, &*no_branch_says),
        (&mut no_object, no_object_says),
        (&mut elsewhere, "the worktree "),
        (
            &mut broken,
            "could not find out whether Git settings changed: ",
        ),
        (
            &mut update,
            "the new changes of the earlier tasks were not brought in yet",
        ),
    ] {
        let ended = fixture.settle();
        assert_eq!(ended.to, TaskState::Error, "{why}");
        let says = format!("{NOT_KNOWN}; {why}");
        assert!(ended.reason.starts_with(&says), "{}", ended.reason);
        assert_eq!(ended.failure, None);
    }

    let ended = Fixture::verifying().settle_while(Some("something runs"));
    assert_eq!(ended.to, TaskState::Error);
    assert_eq!(ended.reason, format!("{NOT_KNOWN}; something runs"));
}

/// Git reads every file for that. A filter that hangs would keep the daemon from starting.
#[test]
fn whether_a_merge_was_interrupted_is_left_to_the_checks() {
    let mut fixture = Fixture::verifying();
    let ran = fixture.home.path().join("ran");
    let filter = format!("touch '{}'; cat", ran.display());
    fixture.repo.git(&["config", "filter.slow.clean", &filter]);
    let attributes = "code filter=slow\n";
    fixture.repo.write(".git/info/attributes", attributes);
    // The branch did not get it.
    let merge = ["commit-tree", "-p", "HEAD", "-m", "merge", "HEAD^{tree}"];
    let merged = fixture.repo.git(&merge);
    let git_dir = git(&fixture.worktree, &["rev-parse", "--absolute-git-dir"]);
    let note = PathBuf::from(git_dir).join("nook-index-is-from");
    fs::write(&note, format!("{} {merged}\n", fixture.head)).unwrap();
    let file = fixture.worktree.join("code");
    fs::write(&file, "theirs\n").unwrap();

    let ended = fixture.settle();

    assert!(!ended.reason.contains("a merge with"), "{}", ended.reason);
    assert!(!ran.exists());
    assert!(note.exists());
    assert_eq!(fs::read_to_string(&file).unwrap(), "theirs\n");
}

/// It can be on a disk that is away for a moment.
#[test]
fn a_worktree_behind_a_link_to_nowhere_is_not_said_to_be_gone() {
    let mut fixture = Fixture::verifying();
    fixture.change(Trigger::CheckFailed);
    fixture.change(Trigger::Recheck);
    fs::rename(&fixture.worktree, fixture.worktree.with_extension("away")).unwrap();
    symlink("nowhere", &fixture.worktree).unwrap();

    let ended = fixture.settle();

    assert_eq!(ended.to, TaskState::Error);
    let link = fixture.worktree.display();
    let says = format!("{NOT_KNOWN}; the link {link} cannot be followed: ");
    assert!(ended.reason.starts_with(&says), "{}", ended.reason);
}

#[test]
fn checks_do_not_begin_again_without_the_worktree() {
    for (cannot_be_read, why) in [(false, "the worktree "), (true, "the link ")] {
        // Nothing was read that needs it, as in a recheck that was cut short.
        let mut fixture = Fixture::verifying();
        fixture.change(Trigger::CheckFailed);
        fixture.change(Trigger::Recheck);
        fs::remove_dir_all(&fixture.worktree).unwrap();
        if cannot_be_read {
            // Nobody can say what is behind a link to itself.
            symlink(&fixture.worktree, &fixture.worktree).unwrap();
        }

        let ended = fixture.settle();

        assert_eq!(ended.to, TaskState::Error);
        let says = format!("{NOT_KNOWN}; {why}");
        assert!(ended.reason.starts_with(&says), "{}", ended.reason);
    }
}
