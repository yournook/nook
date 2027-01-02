mod pulled;

use std::cell::{Cell, LazyCell};
use std::fs;
use std::os::unix::fs::symlink;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use nook_test_support::{TempHome, TestRepo, git, run_until_stopped, system_path};

use super::{Left, MAX_RESTARTS};
use crate::Error;
use crate::records::config::Failure;
use crate::records::limit_wait::{LimitStep, NoResume};
use crate::records::store::EventStore;
use crate::records::store::kept::StopOf;
use crate::records::task::event::samples::sample_limit;
use crate::records::task::{Task, TaskId, TaskState};
use crate::records::transition::Trigger;
use crate::repository::project::ProjectName;
use crate::repository::task_git::TaskGit;
use crate::run::recovery::{record_kept_end, recover};
use crate::run::refs::{Snapshot, note};
use crate::run::tokens;
use crate::system::boot::boot_id;
use crate::system::left::group;
use crate::system::paths::NookDir;
use crate::system::spawn;
use nook_protocol::event::{
    AgentStarted, BuiltOn, CommitRecorded, DiffSummary, Event, HeardOfRefs, ProcessGroupStarted,
    RefChange, RefsChanged, StateChanged, TaskCreated, Update,
};

const NOT_KNOWN: &str = "daemon stopped unexpectedly";

struct Fixture {
    store: EventStore,
    nook: NookDir,
    project: ProjectName,
    id: TaskId,
    worktree: PathBuf,
    head: String,
    repo: TestRepo,
    // The last one, because it removes the files of all others.
    home: TempHome,
}

impl Fixture {
    fn new(interactive: bool) -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let head = repo.write("code", "x\n").commit("initial commit");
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
            home,
        }
    }

    fn running() -> Self {
        let mut fixture = Self::new(false);
        fixture.start_agent();
        fixture
    }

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
            skips_ci: Some(false),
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

    fn keep_end(&mut self, trigger: Trigger, failure: Option<Failure>) {
        let end = StateChanged::new(TaskState::Running, trigger, "the end".to_owned());
        let end = end.unwrap().with_failure(failure);
        self.store.keep_end(self.id, &end);
    }

    fn keep_limit(&mut self) {
        let end = StateChanged::new(TaskState::Running, Trigger::AgentFailed, "limit".to_owned());
        let end = end.unwrap().with_usage_limit(Some(sample_limit()));
        self.store.keep_end(self.id, &end.waiting_for_limit(true));
    }

    fn record_process(&mut self) {
        let started = ProcessGroupStarted {
            pgid: 1,
            boot_id: "another boot".to_owned(),
            leader_started: None,
            mark: None,
        };
        self.store.record_process_group(self.id, started).unwrap();
    }

    fn change_setting(&self) {
        let args = ["config", "--worktree", "core.hooksPath", "hooks"];
        git(&self.worktree, &args);
    }

    fn break_settings(&self) {
        let dir = git(&self.worktree, &["rev-parse", "--git-dir"]);
        fs::write(self.worktree.join(dir).join("config.worktree"), "[broken").unwrap();
    }

    fn settle(&mut self) -> StateChanged {
        self.settle_while(None)
    }

    fn settle_while(&mut self, still_runs: Option<&str>) -> StateChanged {
        self.settle_asking(still_runs, || still_runs.is_some())
    }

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
            asks_with: None,
            time_to_count: &Cell::new(tokens::TIME),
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

    async fn record_running_agent(&mut self) -> Child {
        let mut agent = Command::new("sh");
        agent.args(["-c", &format!("exec {}", run_until_stopped())]);
        let agent = spawn::spawn_blocking(agent.process_group(0)).unwrap();
        let started = ProcessGroupStarted {
            pgid: agent.id(),
            boot_id: boot_id().unwrap(),
            leader_started: group::started(agent.id()).await,
            mark: None,
        };
        self.store.record_process_group(self.id, started).unwrap();
        agent
    }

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

#[test]
fn an_agent_failed_also_if_the_next_one_had_not_started_yet() {
    let mut left = Fixture::running();
    left.store.forget_refs_read(left.id).unwrap();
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

    let mut finished = Fixture::running();
    finished.keep_end(Trigger::AgentSucceeded, None);
    let ended = finished.settle();
    let after = format!("{NOT_KNOWN} after the agent had finished");
    assert_eq!((ended.to, ended.reason), (TaskState::Error, after));
    assert_eq!(ended.failure, Some(Failure::Agent));
}

#[test]
fn a_daemon_whose_store_failed_records_later_how_a_step_ended_but_no_success() {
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

#[tokio::test]
async fn a_store_that_fails_during_the_comparison_ends_the_wait_for_a_limit_only_in_the_next_daemon()
 {
    let limited = || {
        let mut fixture = Fixture::running();
        fixture.keep_limit();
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

/// If the stop was not heeded, the checks would run again and be stopped until they had no restart
/// left (#665).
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

    let mut fixture = Fixture::verifying();
    fixture.store.keep_stop(StopOf::Daemon, |_| true);
    fixture.change_setting();
    let says = "refs or Git settings outside the task branch changed while the task ran: ";
    let ended = fixture.settle();
    assert!(ended.reason.starts_with(says), "{}", ended.reason);
}

/// The list is in the words of the agent, so nothing of nook may look like a part of it.
#[test]
fn what_an_agent_did_last_stays_at_the_end_of_the_reason() {
    let did = "; what it did last, the latest first: command \"ls\"";
    let timed_out = || {
        let mut fixture = Fixture::running();
        let why = format!("it timed out{did}");
        let end = StateChanged::new(TaskState::Running, Trigger::AgentTimedOut, why).unwrap();
        let end = end.with_failure(Some(Failure::Timeout));
        fixture.store.keep_end(fixture.id, &end);
        fixture
    };
    let mut stopped = timed_out();
    stopped.store.keep_stop(StopOf::User, |_| true);
    let reason = stopped.settle().reason;
    assert_eq!(
        reason,
        format!("it timed out; the user stopped the task{did}")
    );

    let reason = timed_out().settle_while(Some("something runs")).reason;
    assert_eq!(reason, format!("it timed out; something runs{did}"));

    // A note about a move of the branch that nobody can read.
    let mut moved = timed_out();
    let dir = git(&moved.worktree, &["rev-parse", "--absolute-git-dir"]);
    fs::create_dir(Path::new(&dir).join("nook-index-is-from")).unwrap();
    let reason = moved.settle().reason;
    assert!(reason.starts_with("it timed out; "), "{reason}");
    assert!(reason.ends_with(did), "{reason}");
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

    let mut stopped = failed();
    stopped.store.keep_stop(StopOf::User, |_| true);
    stopped.break_settings();
    let ended = stopped.settle();
    assert_eq!(ended.reason, "the end; the user stopped the task");
    assert!(ended.interrupted);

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

fn resuming(state: TaskState) -> Fixture {
    let mut left = Fixture::running();
    left.record_process();
    left.keep_limit();
    left.settle();
    left.change(Trigger::ConditionMet);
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
        assert_eq!(ended.failure, None);
        assert!(left.task().next_start().is_some(), "{state}");

        let mut stopped = resuming(state);
        stopped.store.keep_stop(StopOf::Daemon, |_| true);
        assert_eq!(stopped.settle().reason, "the daemon was stopped");
        assert!(stopped.task().next_start().is_some(), "{state}");
    }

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

/// The group is recorded while the command still waits.
#[test]
fn a_resume_whose_daemon_died_before_the_command_of_the_agent_ran_is_tried_again() {
    let mut left = resuming(TaskState::Running);
    left.record_process();
    let ended = left.settle();
    assert_eq!((ended.failure, &*ended.reason), (None, NOT_KNOWN));
    assert!(left.task().next_start().is_some());
}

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

    let mut limited = resuming(TaskState::Running);
    limited.keep_limit();
    assert_eq!(limited.settle().limit_step, Some(LimitStep::Waits));
}

#[test]
fn only_a_resume_after_a_limit_whose_agent_never_started_is_tried_again() {
    let mut ran = resuming(TaskState::Running);
    ran.record_process();
    let started = AgentStarted { pgid: 1 };
    ran.store.record_agent_started(ran.id, started).unwrap();
    let ended = ran.settle();
    assert_eq!(ended.failure, Some(Failure::Agent));
    assert_eq!(ran.task().next_start(), None);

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

/// A filter that hangs in that look would keep the daemon from starting.
#[test]
fn whether_a_merge_was_interrupted_is_left_to_the_checks() {
    let mut fixture = Fixture::verifying();
    let ran = fixture.home.path().join("ran");
    let filter = format!("touch '{}'; cat", ran.display());
    fixture.repo.git(&["config", "filter.slow.clean", &filter]);
    let attributes = "code filter=slow\n";
    fixture.repo.write(".git/info/attributes", attributes);
    let merge = ["commit-tree", "-p", "HEAD", "-m", "merge", "HEAD^{tree}"];
    let merged = fixture.repo.git(&merge);
    let git_dir = git(&fixture.worktree, &["rev-parse", "--absolute-git-dir"]);
    let note = PathBuf::from(git_dir).join("nook-index-is-from");
    fs::write(&note, format!("{} {merged}\0\0end", fixture.head)).unwrap();
    let file = fixture.worktree.join("code");
    fs::write(&file, "theirs\n").unwrap();

    let ended = fixture.settle();

    assert!(!ended.reason.contains("a merge with"), "{}", ended.reason);
    assert!(!ran.exists());
    assert!(note.exists());
    assert_eq!(fs::read_to_string(&file).unwrap(), "theirs\n");
}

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
        let mut fixture = Fixture::verifying();
        fixture.change(Trigger::CheckFailed);
        fixture.change(Trigger::Recheck);
        fs::remove_dir_all(&fixture.worktree).unwrap();
        if cannot_be_read {
            symlink(&fixture.worktree, &fixture.worktree).unwrap();
        }

        let ended = fixture.settle();

        assert_eq!(ended.to, TaskState::Error);
        let says = format!("{NOT_KNOWN}; {why}");
        assert!(ended.reason.starts_with(&says), "{}", ended.reason);
    }
}
