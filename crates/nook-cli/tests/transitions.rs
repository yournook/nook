//! Tests that cause every transition of the task state machine, through the
//! `nook` binary and the daemon that it starts.
//!
//! [`CAUSED_BY`] names the test that causes each row of the transition table,
//! and `every_transition_is_caused_by_a_test` fails if a row has none and
//! [`CAUSED_BY_NOTHING`] does not say that nothing can cause it yet. Each
//! test asserts the final state and reason with `nook status --json`, and
//! [`Fixture::assert_caused`] compares its rows with the recorded events.
//!
//! The last tests make the event store refuse a transition for a while.

mod common;

use std::fs;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

use common::{LONG, StopDaemon, bash, is_alive, pid_in_lock, project, wait_for_details};
use nook_client::Attempt;
use nook_core::records::store::EventStore;
use nook_core::records::task::TaskId;
use nook_core::records::task::TaskState::{
    self, Cleaned, Dropped, Error, Failed, Merged, NeedsReview, Passed, Preparing, Queued, Running,
    Verifying, Waiting,
};
use nook_core::records::transition::{Trigger, transitions};
use nook_core::run::terminal::TerminalSize;
use nook_core::service::protocol::{Request, Response};
use nook_core::system::paths::NookDir;
use nook_protocol::event::{Event, PullRequest};
use nook_test_support::{
    Cli, FakeAgent, FakeCli, FakeGitHub, Merge, Step, TempHome, TestRepo, git,
    live_processes_in_group, run_until_stopped, wait_until, wait_until_exists, write_executable,
};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::Value;

/// A row of the transition table, how the recorded reason starts, and the test
/// in this file that causes it.
type Row = (Option<TaskState>, Trigger, &'static str, &'static str);

#[rustfmt::skip]
const CAUSED_BY: [Row; 81] = [
    (None, Trigger::Run, "a slot was free", "a_task_passes"),
    (None, Trigger::RunAtLimit, "waiting for one of 1 slots", "queued_tasks_start_or_are_cancelled"),
    (None, Trigger::RunWaiting, "a task that it needs is not done", "tasks_wait_for_others"),
    (Some(Waiting), Trigger::DependenciesMet, "every task that it needs is done", "tasks_wait_for_others"),
    (Some(Waiting), Trigger::Cancel, "cancelled before it started", "tasks_wait_for_others"),
    (Some(Waiting), Trigger::Drop, "dropped by the user", "tasks_wait_for_others"),
    (Some(Queued), Trigger::DependencyOpen, "a task that it needs is not done", "tasks_wait_for_others"),
    (Some(Queued), Trigger::SlotFreed, "a slot became free", "queued_tasks_start_or_are_cancelled"),
    (Some(Queued), Trigger::Cancel, "cancelled before it started", "queued_tasks_start_or_are_cancelled"),
    (Some(Preparing), Trigger::PreparationSucceeded, "the worktree is ready", "a_task_passes"),
    (Some(Preparing), Trigger::ChangesConflict, "the changes of task 1 and task 2 conflict in answer", "tasks_that_conflict_keep_another_from_starting"),
    (Some(Preparing), Trigger::PreparationFailed,"setup exited", "setup_fails"),
    (Some(Preparing), Trigger::Interrupted, "setup was interrupted", "setup_is_interrupted"),
    (Some(Preparing), Trigger::DaemonCrashed, "daemon stopped", "the_daemon_crashes_during_setup"),
    (Some(Running), Trigger::AgentSucceeded, "the agent exited with code 0", "a_task_passes"),
    (Some(Running), Trigger::AgentFailed, "the agent exited with code 7", "the_agent_fails"),
    (Some(Running), Trigger::AgentTimedOut, "the agent timed out", "the_agent_times_out"),
    (Some(Running), Trigger::Interrupted, "the agent was interrupted", "the_agent_is_interrupted"),
    (Some(Running), Trigger::DaemonCrashed, "daemon stopped", "the_daemon_crashes_while_the_agent_runs"),
    (Some(Verifying), Trigger::SettingsChanged, "refs or Git settings outside the task branch", "the_agent_changes_a_git_setting"),
    (Some(Verifying), Trigger::CommitFailed, "could not commit", "the_agent_leaves_the_task_branch"),
    (Some(Verifying), Trigger::ChecksPassed, "every check passed", "a_task_passes"),
    (Some(Verifying), Trigger::SignalsFound, "every check passed, but nothing changed", "a_task_that_changed_nothing_needs_review"),
    (Some(Verifying), Trigger::CheckFailed, "checks failed", "checks_fail"),
    (Some(Verifying), Trigger::CheckNotStarted, "could not run the check", "a_check_cannot_be_started"),
    (Some(Verifying), Trigger::Interrupted, "the check \"test\" was interrupted", "a_check_is_interrupted"),
    (Some(Verifying), Trigger::DaemonCrashed, "daemon stopped", "the_daemon_crashes_during_a_check_and_the_commit_is_gone"),
    (Some(Verifying), Trigger::ChecksRestarted, "daemon stopped unexpectedly, so the checks run again", "the_daemon_crashes_during_a_check"),
    (Some(NeedsReview), Trigger::Approve, "approved by the user", "a_task_that_needs_review_is_approved"),
    (Some(NeedsReview), Trigger::Reject, "the empty change is not wanted", "a_task_that_needs_review_is_rejected"),
    (Some(NeedsReview), Trigger::Clean, "removed the worktree", "a_task_that_changed_nothing_needs_review"),
    (Some(Passed), Trigger::Clean, "removed the worktree", "a_task_passes"),
    (Some(Failed), Trigger::Clean, "removed the worktree", "checks_fail"),
    (Some(Error), Trigger::Clean, "removed the worktree", "the_agent_fails"),
    (Some(NeedsReview), Trigger::Recheck, "the user asked for a recheck", "a_task_that_needs_review_is_rechecked"),
    (Some(Failed), Trigger::Recheck, "the user asked for a recheck", "a_failed_task_is_rechecked"),
    (Some(Error), Trigger::Recheck, "the user asked for a recheck", "a_task_that_ended_in_an_error_is_rechecked"),
    (Some(Passed), Trigger::Recheck, "the user let the gates run on what the branch has now: 1 commit by you", "a_task_that_passed_is_rechecked_on_a_new_commit"),
    (Some(Failed), Trigger::Retry, "the user asked for a retry", "a_failed_task_is_retried"),
    (Some(Error), Trigger::Retry, "the user asked for a retry", "a_task_that_ended_in_an_error_is_retried"),
    (Some(Failed), Trigger::RetryAtLimit, "the user asked for a retry, which waits for one of 1 slots", "retries_wait_for_a_slot"),
    (Some(Error), Trigger::RetryAtLimit, "the user asked for a retry, which waits for one of 1 slots", "retries_wait_for_a_slot"),
    (Some(Passed), Trigger::Fix, "the user asked for a fix: the pull request was closed", "tasks_are_fixed_or_wait_for_a_slot"),
    (Some(Failed), Trigger::Fix, "the user asked for a fix: gate did not pass: test", "tasks_are_fixed_or_wait_for_a_slot"),
    (Some(Passed), Trigger::FixAtLimit, "the user asked for a fix: the pull request was closed", "tasks_are_fixed_or_wait_for_a_slot"),
    (Some(Failed), Trigger::FixAtLimit, "the user asked for a fix: gate did not pass: test", "tasks_are_fixed_or_wait_for_a_slot"),
    (Some(NeedsReview), Trigger::Fix, "the user asked for a fix: conflict with the last changes of task 1", "tasks_get_the_new_changes_of_an_earlier_one"),
    (Some(NeedsReview), Trigger::FixAtLimit, "the user asked for a fix: conflict with the last changes of task 1", "tasks_get_the_new_changes_of_an_earlier_one"),
    (Some(NeedsReview), Trigger::Update, "the user asked for the new changes", "tasks_get_the_new_changes_of_an_earlier_one"),
    (Some(Passed), Trigger::Update, "the user asked for the new changes", "tasks_get_the_new_changes_of_an_earlier_one"),
    (Some(Failed), Trigger::Update, "the user asked for the new changes", "tasks_get_the_new_changes_of_an_earlier_one"),
    (Some(Running), Trigger::NothingFixed, "the agent changed nothing", "tasks_are_fixed_or_wait_for_a_slot"),
    (Some(NeedsReview), Trigger::Talk, "the user started a conversation", "every_stopped_task_is_talked_about"),
    (Some(Passed), Trigger::Talk, "the user started a conversation", "every_stopped_task_is_talked_about"),
    (Some(Failed), Trigger::Talk, "the user started a conversation", "every_stopped_task_is_talked_about"),
    (Some(Error), Trigger::Talk, "the user started a conversation", "every_stopped_task_is_talked_about"),
    (Some(Running), Trigger::NothingChanged, "nothing changed in the conversation", "every_stopped_task_is_talked_about"),
    (Some(Queued), Trigger::Drop, "dropped by the user", "tasks_are_dropped_and_run_again"),
    (Some(NeedsReview), Trigger::Drop, "note 3", "tasks_are_dropped_and_run_again"),
    (Some(Passed), Trigger::Drop, "note 1", "tasks_are_dropped_and_run_again"),
    (Some(Failed), Trigger::Drop, "note 2", "tasks_are_dropped_and_run_again"),
    (Some(Error), Trigger::Drop, "note 4", "tasks_are_dropped_and_run_again"),
    (Some(Dropped), Trigger::Retry, "the user asked for a retry", "tasks_are_dropped_and_run_again"),
    (Some(Dropped), Trigger::RetryAtLimit, "the user asked for a retry, which waits for one of 1 slots", "tasks_are_dropped_and_run_again"),
    (Some(NeedsReview), Trigger::Merge, "PR #3", "merged_tasks_are_closed"),
    (Some(Passed), Trigger::Merge, "PR #1", "merged_tasks_are_closed"),
    (Some(Failed), Trigger::Merge, "PR #2", "merged_tasks_are_closed"),
    (Some(NeedsReview), Trigger::Resume, "the user resumed the task", "every_stopped_task_is_resumed"),
    (Some(Passed), Trigger::Resume, "the user resumed the task", "every_stopped_task_is_resumed"),
    (Some(Failed), Trigger::Resume, "the user resumed the task", "every_stopped_task_is_resumed"),
    (Some(Error), Trigger::Resume, "the user resumed the task", "every_stopped_task_is_resumed"),
    (Some(Dropped), Trigger::Resume, "the user resumed the task", "every_stopped_task_is_resumed"),
    (Some(NeedsReview), Trigger::ResumeAtLimit, "the user resumed the task, which waits for one of 1 slots", "every_stopped_task_is_resumed"),
    (Some(Passed), Trigger::ResumeAtLimit, "the user resumed the task, which waits for one of 1 slots", "every_stopped_task_is_resumed"),
    (Some(Failed), Trigger::ResumeAtLimit, "the user resumed the task, which waits for one of 1 slots", "every_stopped_task_is_resumed"),
    (Some(Error), Trigger::ResumeAtLimit, "the user resumed the task, which waits for one of 1 slots", "every_stopped_task_is_resumed"),
    (Some(Dropped), Trigger::ResumeAtLimit, "the user resumed the task, which waits for one of 1 slots", "every_stopped_task_is_resumed"),
    (Some(Preparing), Trigger::ConversationGone, "the record of its last conversation is gone", "a_conversation_is_gone_when_its_agent_is_to_go_on"),
    (Some(Running), Trigger::ConversationGone, "Claude Code does not know its last conversation anymore", "a_conversation_is_gone_when_its_agent_is_to_go_on"),
    (Some(Verifying), Trigger::ConflictToSolve, "the last changes of main conflict in code", "the_agent_is_asked_to_solve_a_conflict_before_the_gates"),
    (Some(Running), Trigger::SolvingFailed, "Claude Code does not know its last conversation anymore", "the_agent_is_asked_to_solve_a_conflict_before_the_gates"),
];

/// The rows that nothing in Nook causes yet. Whoever makes something cause one moves it to
/// [`CAUSED_BY`], with the test.
#[rustfmt::skip]
const CAUSED_BY_NOTHING: [(Option<TaskState>, Trigger); 8] = [
    (Some(Failed), Trigger::AutoRetry),
    (Some(Failed), Trigger::AutoRetryAtLimit),
    (Some(Error), Trigger::AutoRetry),
    (Some(Error), Trigger::AutoRetryAtLimit),
    (Some(Queued), Trigger::ConditionMet),
    (Some(Error), Trigger::ConditionMet),
    (Some(Error), Trigger::ConditionMetAtLimit),
    (Some(Queued), Trigger::ResourcesLow),
];

/// A check that passes.
const PASSING: &str = "[[gate]]\nname = \"test\"\ncommand = \"true\"\n";

/// An agent, or a setup or check command, that creates `ready` in the worktree
/// and then waits with a background process until both are killed.
fn waiting() -> FakeAgent {
    let never = || Step::WaitForFile(PathBuf::from("never"));
    FakeAgent::new()
        .step(Step::Background(vec![never()]))
        .write("ready", "")
        .step(never())
}

/// The registered project `app` with one slot.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// `config` continues the `[[agent]]` entry of `nook.toml`. `{waiting}` in it
    /// is the path of a [`waiting`] script.
    fn new(agent: &FakeAgent, config: &str) -> Self {
        let home = TempHome::new();
        let agent = agent.write_to(home.path());
        Self::with_command(home, agent.path(), config)
    }

    /// The agent runs `command`.
    fn with_command(home: TempHome, command: &Path, config: &str) -> Self {
        let waiting = waiting().write_to(&home.path().join("waiting"));
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "max_parallel = 1\n[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n{}",
            command.display(),
            config.replace("{waiting}", &waiting.path().to_string_lossy())
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command
            .args(args)
            .current_dir(self.repo.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// Runs `nook` with `args`, which must exit with `code`.
    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> Output {
        let nook = self.command(args).spawn().expect("nook should run");
        let id = nook.id();
        let output = nook.wait_with_output().expect("nook should run");
        if output.status.code().is_none() {
            // The daemon logs the ID of every process that it stops because of a task.
            let log = fs::read_to_string(self.home.nook_dir().join("daemon.log"));
            panic!("a signal ended nook {args:?}, process {id}: {output:?}\n{log:?}");
        }
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        output
    }

    /// The state and the reason that `nook status <id> --json` prints.
    #[track_caller]
    fn status(&self, id: u64) -> (String, String) {
        let output = self.nook(&["status", &id.to_string(), "--json"], 0);
        let json: Value = serde_json::from_slice(&output.stdout).expect("the output is JSON");
        let field = |name: &str| {
            let value = json["task"][name].as_str();
            value.expect("the field is a string").to_owned()
        };
        (field("state"), field("reason"))
    }

    /// The `task` of `nook status <id> --json`.
    #[track_caller]
    fn details(&self, id: u64) -> Value {
        let output = self.nook(&["status", &id.to_string(), "--json"], 0);
        let mut json: Value = serde_json::from_slice(&output.stdout).expect("the output is JSON");
        json["task"].take()
    }

    #[track_caller]
    fn assert_status(&self, id: u64, state: TaskState, reason: &str) {
        let expected = (state.as_str().to_owned(), reason.to_owned());
        assert_eq!(self.status(id), expected, "task {id}");
    }

    fn wait_for_state(&self, id: u64, state: TaskState) {
        let status = || self.details(id);
        wait_for_details(LONG, &self.home, id, status, |details| {
            details["state"] == state.as_str()
        });
    }

    /// Records that task `id` has `number` as its pull request, with the last commit.
    fn record_pull_request(&self, id: u64, number: u64) {
        let pull_request = PullRequest {
            number,
            url: format!("https://github.com/yournook/app/pull/{number}"),
            title: "t".to_owned(),
            commit: self.repo.git(&["rev-parse", &format!("nook/{id}")]),
        };
        let mut store = EventStore::open(&NookDir::new(self.home.nook_dir()), &project())
            .expect("the store should open");
        let task = TaskId::new(id).expect("it is not 0");
        let recorded = store.record_pull_request(task, pull_request);
        recorded.expect("it should be recorded");
    }

    /// Sends `request` to the daemon as the terminal UI does.
    #[track_caller]
    fn request(&self, request: &Request) -> Response {
        let nook = NookDir::new(self.home.nook_dir());
        let Ok(Attempt::Ready(mut connection)) = nook_client::attempt(&nook) else {
            panic!("the daemon should answer");
        };
        connection.request(request).expect("it should not refuse")
    }

    /// Confirms everything that is wrong with task `id`, and returns its state then.
    #[track_caller]
    fn fix(&self, id: u64) -> TaskState {
        let (project, task) = (project(), TaskId::new(id).expect("it is not 0"));
        let plan = self.request(&Request::PlanFix {
            project: project.clone(),
            task,
            adds: 0,
        });
        let Response::FixPlan(plan) = plan else {
            panic!("another answer: {plan:?}");
        };
        let fixed = self.request(&Request::FixTask {
            project,
            task,
            faults: plan.faults(),
            prompt: plan.prompt,
            as_of: plan.as_of,
            agent: None,
        });
        let Response::Task(report) = fixed else {
            panic!("another answer: {fixed:?}");
        };
        report.state
    }

    fn worktree(&self, id: u64) -> PathBuf {
        self.home
            .nook_dir()
            .join(format!("worktrees/app/nook-{id}"))
    }

    /// Waits until a process of task `id` has created `ready` in its worktree.
    fn wait_until_ready(&self, id: u64) {
        let ready = self.worktree(id).join("ready");
        wait_until(LONG, || {
            if ready.exists() {
                Ok(())
            } else {
                // Not the status, because the task may not exist yet.
                Err(self.events())
            }
        });
    }

    /// Every event of every task.
    fn events(&self) -> Vec<Event> {
        let store = EventStore::open(&NookDir::new(self.home.nook_dir()), &project())
            .expect("the store should open");
        let tasks = store.tasks().expect("the tasks should be read");
        tasks
            .into_iter()
            .flat_map(|task| store.events(task.id).expect("the events should be read"))
            .map(|recorded| recorded.event)
            .collect()
    }

    /// The process groups that were started, in order.
    fn process_groups(&self) -> Vec<u32> {
        self.events()
            .into_iter()
            .filter_map(|event| match event {
                Event::ProcessGroupStarted(started) => Some(started.pgid),
                _ => None,
            })
            .collect()
    }

    /// Asserts that no process that nook started is left.
    #[track_caller]
    fn assert_no_process_left(&self) {
        let groups = self.process_groups();
        assert!(!groups.is_empty(), "no process was started");
        for pgid in groups {
            assert_eq!(live_processes_in_group(pgid), Vec::<u32>::new());
        }
    }

    /// Asserts that the events hold every row of [`CAUSED_BY`] that names
    /// `test`.
    #[track_caller]
    fn assert_caused(&self, test: &str) {
        let recorded: Vec<(Option<TaskState>, TaskState, String)> = self
            .events()
            .into_iter()
            .filter_map(|event| match event {
                Event::TaskCreated(created) => Some((None, created.state, created.reason)),
                Event::StateChanged(change) => Some((Some(change.from), change.to, change.reason)),
                _ => None,
            })
            .collect();
        let rows: Vec<Row> = CAUSED_BY.into_iter().filter(|row| row.3 == test).collect();
        assert!(!rows.is_empty(), "CAUSED_BY does not name {test}");
        for (from, trigger, reason, _) in rows {
            let (_, _, to) = transitions()
                .find(|row| (row.0, row.1) == (from, trigger))
                .expect("the row is in the transition table");
            assert!(
                recorded
                    .iter()
                    .any(|event| (event.0, event.1) == (from, to) && event.2.starts_with(reason)),
                "no event for {from:?} on {trigger}: {recorded:#?}"
            );
        }
    }
}

#[test]
fn tasks_are_dropped_and_run_again() {
    // Task 2 fails, 3 needs review, 4 ends in an error, and 5 waits in its setup.
    let config = r#"[worktree]
setup = 'test $NOOK_TASK_ID != 4 && { test $NOOK_TASK_ID != 5 || exec {waiting}; }'
[[gate]]
name = "test"
command = "test $NOOK_TASK_ID != 2"
[[gate]]
name = "look"
command = "test $NOOK_TASK_ID != 3"
on_fail = "review"
"#;
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"), config);
    let _stop = StopDaemon(&fixture.home);
    for (id, code) in [(1, 0), (2, 4), (3, 6), (4, 5)] {
        fixture.nook(&["run", "a prompt", "--wait"], code);
        let (id_text, note) = (id.to_string(), format!("note {id}"));
        fixture.nook(&["task", "drop", &id_text, "--note", &note], 0);
        fixture.assert_status(id, Dropped, &note);
        assert!(!fixture.worktree(id).exists());
    }
    fixture.nook(&["run", "a prompt"], 0);
    fixture.wait_until_ready(5);
    fixture.nook(&["run", "a prompt"], 0);
    fixture.nook(&["task", "drop", "6"], 0);
    fixture.assert_status(6, Dropped, "dropped by the user");

    fixture.nook(&["task", "retry", "1"], 0);
    fixture.wait_for_state(1, Queued);
    fixture.nook(&["task", "stop", "5"], 0);
    fixture.wait_for_state(1, Passed);
    fixture.nook(&["task", "retry", "3"], 0);
    fixture.wait_for_state(3, NeedsReview);
    fixture.assert_caused("tasks_are_dropped_and_run_again");
}

#[test]
fn merged_tasks_are_closed() {
    // Task 2 fails, and 3 needs review.
    let config = r#"[[gate]]
name = "test"
command = "test $NOOK_TASK_ID != 2"
[[gate]]
name = "look"
command = "test $NOOK_TASK_ID != 3"
on_fail = "review"
"#;
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"), config);
    let github = FakeGitHub::new(fixture.home.path());
    let remote = github.repository();
    let remote = remote.to_str().expect("the path is UTF-8");
    fixture.repo.git(&["push", "-q", remote, "main"]);
    let mut start = fixture.command(&["daemon", "start"]);
    start
        .env("SHELL", "/bin/sh")
        .env("NOOK_FOLLOW_EVERY_MS", "50");
    assert!(start.status().expect("nook should run").success());
    let _stop = StopDaemon(&fixture.home);

    for (id, code) in [(1, 0), (2, 4), (3, 6)] {
        fixture.nook(&["run", "a prompt", "--wait"], code);
        // Its last run was pushed. Nook itself pushes only what passed, and the last run
        // of a task can be another one on the same commit.
        let branch = format!("nook/{id}");
        fixture.repo.git(&["push", "-q", remote, &branch]);
        let number = github.open(&branch);
        fixture.record_pull_request(id, number);

        github.merge(number, Merge::Commit);

        fixture.wait_for_state(id, Merged);
        fixture.assert_status(id, Merged, &format!("PR #{number}"));
        assert!(!fixture.worktree(id).exists());
    }
    fixture.assert_caused("merged_tasks_are_closed");
}

#[test]
fn every_transition_is_caused_by_a_test() {
    let output = Command::new(std::env::current_exe().expect("the test binary has a path"))
        .args(["--list", "--format", "terse"])
        .output()
        .expect("the test binary should run");
    let list = String::from_utf8(output.stdout).expect("the list is UTF-8");
    let tests: Vec<&str> = list
        .lines()
        .filter_map(|line| line.strip_prefix("transitions::")?.strip_suffix(": test"))
        .collect();

    for (from, trigger, _) in transitions() {
        let is_caused = { CAUSED_BY.iter() }
            .any(|row| (row.0, row.1) == (from, trigger) && tests.contains(&row.3));
        assert!(
            is_caused != CAUSED_BY_NOTHING.contains(&(from, trigger)),
            "either a test causes {trigger} from {from:?}, or CAUSED_BY_NOTHING names it"
        );
    }
    let rows = CAUSED_BY.len() + CAUSED_BY_NOTHING.len();
    assert_eq!(rows, transitions().count(), "a row is too many");
}

#[test]
fn a_task_passes() {
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"), PASSING);
    let _stop = StopDaemon(&fixture.home);

    fixture.nook(&["run", "a prompt", "--wait"], 0);

    fixture.assert_status(1, Passed, "every check passed");
    assert_eq!(fixture.repo.git(&["show", "nook/1:added"]), "x");

    fixture.nook(&["task", "clean", "1"], 0);
    fixture.assert_status(
        1,
        Cleaned,
        "removed the worktree and kept the branch because it has commits not merged into main",
    );
    fixture.assert_caused("a_task_passes");
}

#[test]
fn a_task_that_changed_nothing_needs_review() {
    let fixture = Fixture::new(&FakeAgent::new(), PASSING);
    let _stop = StopDaemon(&fixture.home);
    let detail = format!(
        "nothing changed compared to the base commit {}",
        fixture.repo.head()
    );

    fixture.nook(&["run", "a prompt", "--wait"], 6);

    let reason = format!("every check passed, but {detail}");
    fixture.assert_status(1, NeedsReview, &reason);
    let signals = || {
        let output = fixture.nook(&["status", "1", "--json"], 0);
        let mut json: Value = serde_json::from_slice(&output.stdout).expect("the output is JSON");
        json["task"]["signals"].take()
    };
    let expected = serde_json::json!([{ "kind": "nothing_changed", "detail": detail }]);
    assert_eq!(signals(), expected);

    // The next daemon finds the task as it was.
    let daemon = pid_in_lock(&fixture.home).expect("a daemon should run");
    kill_process(daemon, Signal::KILL).expect("SIGKILL should be sent");
    wait_until(LONG, || {
        (!is_alive(daemon)).then_some(()).ok_or("still alive")
    });
    fixture.assert_status(1, NeedsReview, &reason);
    assert_ne!(pid_in_lock(&fixture.home), Some(daemon));
    assert_eq!(signals(), expected);

    fixture.nook(&["task", "clean", "1"], 0);
    fixture.assert_status(
        1,
        Cleaned,
        "removed the worktree and deleted the merged branch",
    );
    fixture.assert_caused("a_task_that_changed_nothing_needs_review");
}

#[test]
fn a_task_that_needs_review_is_approved() {
    let fixture = Fixture::new(&FakeAgent::new(), PASSING);
    let _stop = StopDaemon(&fixture.home);
    let commit = fixture.repo.head();
    let detail = format!("nothing changed compared to the base commit {commit}");
    fixture.nook(&["run", "a prompt", "--wait"], 6);

    let output = fixture.nook(&["task", "approve", "1"], 0);

    assert_eq!(String::from_utf8_lossy(&output.stdout), "approved task 1\n");
    fixture.assert_status(1, Passed, "approved by the user");
    let text = fixture.nook(&["status", "1"], 0).stdout;
    let text = String::from_utf8(text).expect("the output is UTF-8");
    assert!(text.starts_with("task 1 passed\n"), "{text}");
    assert!(text.contains(&format!("\nsignals\n  nothing_changed  {detail}\n")));
    let decision = text
        .split("\ndecision\n")
        .nth(1)
        .expect("a decision section");
    let section = decision.split("\n\n").next().expect("a section");
    assert_eq!(
        section,
        format!("  verdict  approved by the user\n  commit   {commit}")
    );
    let expected_decision = serde_json::json!({
        "by": "user",
        "commit": commit,
        "verdict": "approved",
        "reason": null,
    });
    let details = fixture.details(1);
    assert_eq!(details["decision"], expected_decision);
    assert_eq!(
        details["signals"],
        serde_json::json!([{ "kind": "nothing_changed", "detail": detail }])
    );

    fixture.nook(&["task", "clean", "1"], 0);
    let details = fixture.details(1);
    assert_eq!(details["state"], "cleaned");
    assert_eq!(details["decision"], expected_decision);
    assert_eq!(details["signals"].as_array().map(Vec::len), Some(1));
    fixture.assert_caused("a_task_that_needs_review_is_approved");
}

#[test]
fn a_task_that_needs_review_is_rejected() {
    let fixture = Fixture::new(&FakeAgent::new(), PASSING);
    let _stop = StopDaemon(&fixture.home);
    let commit = fixture.repo.head();
    fixture.nook(&["run", "a prompt", "--wait"], 6);

    let reason = "the empty change is not wanted";
    let output = fixture.nook(&["task", "reject", "1", "--reason", reason], 0);

    assert_eq!(String::from_utf8_lossy(&output.stdout), "rejected task 1\n");
    fixture.assert_status(1, Failed, reason);
    let text = fixture.nook(&["status", "1"], 0).stdout;
    let text = String::from_utf8(text).expect("the output is UTF-8");
    assert!(text.starts_with("task 1 failed\n"), "{text}");
    let decision = text
        .split("\ndecision\n")
        .nth(1)
        .expect("a decision section");
    let section = decision.split("\n\n").next().expect("a section");
    assert_eq!(
        section,
        format!("  verdict  rejected by the user\n  reason   {reason}\n  commit   {commit}")
    );
    let details = fixture.details(1);
    assert_eq!(
        details["decision"],
        serde_json::json!({
            "by": "user",
            "commit": commit,
            "verdict": "rejected",
            "reason": reason,
        })
    );
    assert_eq!(details["signals"].as_array().map(Vec::len), Some(1));
    // A rejected task keeps its worktree and branch.
    assert!(fixture.worktree(1).is_dir());
    fixture.repo.git(&["rev-parse", "--verify", "nook/1"]);
    fixture.assert_caused("a_task_that_needs_review_is_rejected");
}

#[test]
fn checks_fail() {
    let config = format!(
        "[[gate]]\nname = \"test\"\ncommand = \"exit 9\"\n\
         [[gate]]\nname = \"slow\"\ncommand = \"{}\"\ntimeout = \"1s\"\n",
        run_until_stopped()
    );
    let fixture = Fixture::new(&FakeAgent::new(), &config);
    let _stop = StopDaemon(&fixture.home);

    fixture.nook(&["run", "a prompt", "--wait"], 4);

    fixture.assert_status(
        1,
        Failed,
        "checks failed: \"test\" exited with code 9, \"slow\" did not finish in 1s",
    );
    fixture.assert_no_process_left();

    fixture.nook(&["task", "clean", "1"], 0);
    fixture.assert_status(
        1,
        Cleaned,
        "removed the worktree and deleted the merged branch",
    );
    fixture.assert_caused("checks_fail");
}

#[test]
fn a_task_that_needs_review_is_rechecked() {
    let fixture = Fixture::new(&FakeAgent::new(), PASSING);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--wait"], 6);

    let output = fixture.nook(&["task", "recheck", "1"], 0);

    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "rechecking task 1\n"
    );
    fixture.wait_for_state(1, NeedsReview);
    let detail = format!(
        "nothing changed compared to the base commit {}",
        fixture.repo.head()
    );
    fixture.assert_status(1, NeedsReview, &format!("every check passed, but {detail}"));
    fixture.assert_caused("a_task_that_needs_review_is_rechecked");
}

#[test]
fn a_failed_task_is_rechecked() {
    let fixture = Fixture::new(
        &FakeAgent::new(),
        "[[gate]]\nname = \"test\"\ncommand = \"exit 9\"\n",
    );
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--wait"], 4);

    fixture.nook(&["task", "recheck", "1"], 0);

    fixture.wait_for_state(1, Failed);
    fixture.assert_status(1, Failed, "checks failed: \"test\" exited with code 9");
    fixture.assert_caused("a_failed_task_is_rechecked");
}

#[test]
fn a_task_that_passed_is_rechecked_on_a_new_commit() {
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"), PASSING);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--wait"], 0);
    let worktree = fixture.home.nook_dir().join("worktrees/app/nook-1");
    git(
        &worktree,
        &["commit", "-q", "--allow-empty", "-m", "by hand"],
    );
    let commit = git(&worktree, &["rev-parse", "HEAD"]);

    fixture.nook(&["task", "recheck", "1"], 0);

    wait_for_details(
        LONG,
        &fixture.home,
        1,
        || fixture.details(1),
        |details| details["state"] == "passed" && details["commit"] == *commit,
    );
    fixture.assert_caused("a_task_that_passed_is_rechecked_on_a_new_commit");
}

#[test]
fn a_task_that_ended_in_an_error_is_rechecked() {
    // The check waits until it is stopped, and passes once `go` exists.
    let go = |fixture: &Fixture| fixture.home.path().join("go");
    let config = format!(
        "[[gate]]\nname = \"test\"\ncommand = '''test -e \"$HOME/go\" || \
         {{ touch \"$NOOK_CHECK_DIR/ready\"; exec {}; }}'''\n",
        run_until_stopped()
    );
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"), &config);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt"], 0);
    let ready = fixture
        .home
        .nook_dir()
        .join("projects/app/logs/1/check-1.files/ready");
    wait_until(LONG, || {
        ready.exists().then_some(()).ok_or_else(|| fixture.events())
    });
    fixture.nook(&["task", "stop", "1"], 0);
    fixture.assert_status(1, Error, "the check \"test\" was interrupted by the user");
    fs::write(go(&fixture), "").expect("the file should be written");

    fixture.nook(&["task", "recheck", "1"], 0);

    fixture.wait_for_state(1, Passed);
    fixture.assert_status(1, Passed, "every check passed");
    fixture.assert_caused("a_task_that_ended_in_an_error_is_rechecked");
}

#[test]
fn a_failed_task_is_retried() {
    let fixture = Fixture::new(
        &FakeAgent::new().write("added", "x\n"),
        "[[gate]]\nname = \"test\"\ncommand = \"exit 9\"\n",
    );
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--wait"], 4);

    fixture.nook(&["task", "retry", "1"], 0);

    fixture.wait_for_state(1, Failed);
    fixture.assert_status(1, Failed, "checks failed: \"test\" exited with code 9");
    fixture.assert_caused("a_failed_task_is_retried");
}

#[test]
fn a_task_that_ended_in_an_error_is_retried() {
    let fixture = Fixture::new(&FakeAgent::new().exit(7), PASSING);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--wait"], 5);

    fixture.nook(&["task", "retry", "1"], 0);

    fixture.wait_for_state(1, Error);
    fixture.assert_status(1, Error, "the agent exited with code 7");
    fixture.assert_caused("a_task_that_ended_in_an_error_is_retried");
}

#[test]
fn retries_wait_for_a_slot() {
    // The third task waits, and the check of the first one fails.
    let agent = FakeAgent::new()
        .write("ready", "")
        .step(Step::WaitForFile(PathBuf::from("go")));
    let config = "[[gate]]\nname = \"test\"\ncommand = \"test ! -e bad\"\n";
    let fixture = Fixture::new(&agent, config);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt"], 0);
    fixture.wait_until_ready(1);
    fs::write(fixture.worktree(1).join("bad"), "").expect("the file should be written");
    fs::write(fixture.worktree(1).join("go"), "").expect("the gate should open");
    fixture.wait_for_state(1, Failed);
    fixture.nook(&["run", "a prompt"], 0);
    fixture.wait_until_ready(2);
    fixture.nook(&["task", "stop", "2"], 0);
    fixture.nook(&["run", "a prompt"], 0);
    fixture.wait_until_ready(3);

    for id in ["1", "2"] {
        fixture.nook(&["task", "retry", id], 0);
    }

    let reason = "the user asked for a retry, which waits for one of 1 slots";
    fixture.assert_status(1, Queued, reason);
    fixture.assert_status(2, Queued, reason);
    for id in [3, 2] {
        fs::write(fixture.worktree(id).join("go"), "").expect("the gate should open");
    }
    fixture.wait_for_state(2, Passed);
    fixture.assert_status(1, Failed, "checks failed: \"test\" exited with code 1");
    fixture.assert_caused("retries_wait_for_a_slot");
}

/// The project with a Claude Code that changes something in each run. Task 2 fails, 3 needs
/// review, and the setup of each task from number `waits` on keeps the slot.
fn with_claude_code(waits: u64) -> (Fixture, FakeCli) {
    let home = TempHome::new();
    let claude = FakeCli::write_to(&home.path().join("agent"), Cli::ClaudeCode);
    claude.will_call(&[bash("echo x >> added")]);
    let config = format!(
        r#"kind = "claude-code"
args = ["{{prompt}}"]
[worktree]
setup = 'test $NOOK_TASK_ID -lt {waits} || exec {{waiting}}'
[[gate]]
name = "test"
command = "test $NOOK_TASK_ID != 2"
[[gate]]
name = "look"
command = "test $NOOK_TASK_ID != 3"
on_fail = "review"
"#
    );
    let fixture = Fixture::with_command(home, &claude.path(), &config);
    (fixture, claude)
}

#[test]
fn every_stopped_task_is_resumed() {
    let (fixture, claude) = with_claude_code(6);
    let _stop = StopDaemon(&fixture.home);
    let resume = |id: u64| fixture.nook(&["task", "resume", &id.to_string()], 0);
    // Task 4 ends in an error, and 5 is dropped.
    for (id, code) in [(1, 0), (2, 4), (3, 6), (4, 5), (5, 0)] {
        if id == 4 {
            claude.will_fail("failed", "");
        }
        fixture.nook(&["run", "a prompt", "--wait"], code);
        if id == 4 {
            claude.will_succeed();
        }
    }
    fixture.nook(&["task", "drop", "5"], 0);

    for (id, state) in [(1, Passed), (2, Failed), (3, NeedsReview), (5, Passed)] {
        resume(id);
        fixture.wait_for_state(id, state);
    }
    claude.will_fail("failed", "");
    resume(4);
    fixture.wait_for_state(4, Error);
    claude.will_succeed();
    fixture.nook(&["task", "drop", "5"], 0);

    fixture.nook(&["run", "a prompt"], 0);
    fixture.wait_until_ready(6);
    for id in 1..=5 {
        resume(id);
        let reason = "the user resumed the task, which waits for one of 1 slots";
        fixture.assert_status(id, Queued, reason);
    }
    fixture.nook(&["task", "stop", "6"], 0);
    let ends = [Passed, Failed, NeedsReview, Passed, Passed];
    for (id, state) in (1..).zip(ends) {
        fixture.wait_for_state(id, state);
    }
    fixture.assert_caused("every_stopped_task_is_resumed");
}

#[test]
fn a_conversation_is_gone_when_its_agent_is_to_go_on() {
    let (fixture, claude) = with_claude_code(3);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--wait"], 0);
    fixture.nook(&["run", "a prompt", "--wait"], 4);
    let reported = |event| match event {
        Event::SessionReported(reported) => reported.transcript,
        _ => None,
    };
    let record = fixture.events().into_iter().find_map(reported);
    let record = record.expect("the agent of task 1 named its file");
    fixture.nook(&["run", "a prompt"], 0);
    fixture.wait_until_ready(3);
    // It is there when the user asks, and gone when the agent is to start.
    fixture.nook(&["task", "resume", "1"], 0);
    fs::remove_file(&record).expect("the record was there");
    fixture.nook(&["task", "stop", "3"], 0);
    fixture.wait_for_state(1, Failed);

    claude.will_forget();
    fixture.nook(&["task", "resume", "2"], 0);
    fixture.wait_for_state(2, Failed);

    for id in [1, 2] {
        let (_, reason) = fixture.status(id);
        let asks = "; retry the task in a new conversation?";
        assert!(reason.ends_with(asks), "{reason}");
    }
    fixture.assert_caused("a_conversation_is_gone_when_its_agent_is_to_go_on");
}

/// The agent of task 2 does not know its conversation anymore, so the gates run without the merge.
#[test]
fn the_agent_is_asked_to_solve_a_conflict_before_the_gates() {
    let (fixture, claude) = with_claude_code(9);
    claude.will_call(&[bash(
        "if [ -e code ]; then git merge -q theirs; echo both > code; git commit -qam Merge; \
         else echo mine > code; fi",
    )]);
    let github = FakeGitHub::new(fixture.home.path());
    github.be_origin_of(&fixture.repo);
    fixture.repo.git(&["switch", "-q", "-c", "theirs"]);
    fixture.repo.write("code", "theirs\n");
    let theirs = fixture.repo.commit("what others did");
    let remote = github.repository();
    let remote = remote.to_str().expect("the path is UTF-8");
    fixture.repo.git(&["push", "-q", remote, "theirs:main"]);
    fixture.repo.git(&["switch", "-q", "main"]);
    let mut start = fixture.command(&["daemon", "start"]);
    start.env("SHELL", "/bin/sh");
    assert!(start.status().expect("nook should run").success());
    let _stop = StopDaemon(&fixture.home);

    fixture.nook(&["run", "a prompt", "--wait"], 0);
    claude.will_forget();
    fixture.nook(&["run", "a prompt", "--wait"], 4);

    let has_theirs = |id: u64| {
        let branch = format!("nook/{id}");
        let base = fixture.repo.git(&["merge-base", &theirs, &branch]);
        base == theirs
    };
    assert_eq!([has_theirs(1), has_theirs(2)], [true, false]);
    fixture.assert_caused("the_agent_is_asked_to_solve_a_conflict_before_the_gates");
}

#[test]
fn tasks_are_fixed_or_wait_for_a_slot() {
    // Task 2 fails, and 3 keeps the only slot. The agent does the same again, which
    // changes nothing.
    let config = r#"args = ["{prompt}"]
[worktree]
setup = 'test $NOOK_TASK_ID != 3 || exec {waiting}'
[[gate]]
name = "test"
command = "test $NOOK_TASK_ID != 2"
"#;
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"), config);
    let github = FakeGitHub::new(fixture.home.path());
    let remote = github.repository();
    let remote = remote.to_str().expect("the path is UTF-8");
    let mut start = fixture.command(&["daemon", "start"]);
    start.env("SHELL", "/bin/sh");
    assert!(start.status().expect("nook should run").success());
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--wait"], 0);
    fixture.nook(&["run", "a prompt", "--wait"], 4);
    fixture.repo.git(&["push", "-q", remote, "main", "nook/1"]);
    let number = github.open("nook/1");
    fixture.record_pull_request(1, number);
    github.close(number);

    for (id, state) in [(1, Passed), (2, Failed)] {
        assert_eq!(fixture.fix(id), Preparing);
        fixture.wait_for_state(id, state);
    }
    fixture.nook(&["run", "a prompt"], 0);
    fixture.wait_until_ready(3);
    for id in [1, 2] {
        assert_eq!(fixture.fix(id), Queued);
    }

    fixture.assert_caused("tasks_are_fixed_or_wait_for_a_slot");
}

#[test]
fn every_stopped_task_is_talked_about() {
    let config = "interactive_args = [\"{prompt}\"]\n\
                  [[agent]]\nname = \"broken\"\ncommand = \"false\"\n\
                  args = [\"{prompt}\"]\ninteractive_args = [\"{prompt}\"]\n\
                  [[agent]]\nname = \"asks\"\ncommand = \"sh\"\n\
                  args = [\"-c\", \"echo x > added\", \"{prompt}\"]\n\
                  interactive_args = [\"-c\", 'touch \"$HOME/asks\"; read -r line', \"{prompt}\"]\n\
                  [[gate]]\nname = \"test\"\ncommand = \"test $NOOK_TASK_ID != 2\"\n";
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"), config);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--wait"], 0);
    fixture.nook(&["run", "a prompt", "--wait"], 4);
    fixture.nook(&["run", "a prompt", "--wait", "--scope", "src/**"], 6);
    fixture.nook(&["run", "a prompt", "--wait", "--agent", "broken"], 5);
    fixture.nook(&["run", "a prompt", "--wait", "--agent", "asks"], 0);
    let connection = || {
        let nook = NookDir::new(fixture.home.nook_dir());
        let Ok(Attempt::Ready(connection)) = nook_client::attempt(&nook) else {
            panic!("the daemon should answer");
        };
        connection
    };
    let start = |id| {
        let (project, task) = (project(), TaskId::new(id).expect("the ID is valid"));
        let request = Request::StartConversation { project, task };
        let started = connection().request_task(&request);
        assert_eq!(started.expect("it starts").state, Running);
        task
    };

    // The agent does the same again, which changes nothing, so the task is as before.
    for (id, state) in [(1, Passed), (2, Failed), (3, NeedsReview), (4, Error)] {
        start(id);
        fixture.wait_for_state(id, state);
    }

    // The user writes something, and the agent changes nothing.
    let task = start(5);
    let asks = fixture.home.path().join("asks");
    wait_until(LONG, || asks.exists().then_some(()).ok_or("no agent yet"));
    let size = |length| NonZeroU16::new(length).expect("a size is not 0");
    let size = TerminalSize {
        rows: size(24),
        cols: size(80),
    };
    let attached = connection().attach(project(), task, size);
    let (_reader, writer) = attached.expect("the request is sent");
    writer.input(b"thanks\r").expect("the line is sent");
    fixture.wait_for_state(5, Passed);

    fixture.assert_caused("every_stopped_task_is_talked_about");
}

#[test]
fn the_agent_fails() {
    let fixture = Fixture::new(&FakeAgent::new().exit(7), PASSING);
    let _stop = StopDaemon(&fixture.home);

    fixture.nook(&["run", "a prompt", "--wait"], 5);

    fixture.assert_status(1, Error, "the agent exited with code 7");

    fixture.nook(&["task", "clean", "1"], 0);
    fixture.assert_status(
        1,
        Cleaned,
        "removed the worktree and deleted the merged branch",
    );
    fixture.assert_caused("the_agent_fails");
}

#[test]
fn the_agent_times_out() {
    let fixture = Fixture::new(&waiting(), &format!("timeout = \"1s\"\n{PASSING}"));
    let _stop = StopDaemon(&fixture.home);

    fixture.nook(&["run", "a prompt", "--wait"], 5);

    fixture.assert_status(1, Error, "the agent timed out after 1s");
    fixture.assert_no_process_left();
    fixture.assert_caused("the_agent_times_out");
}

#[test]
fn setup_fails() {
    let config = format!("[worktree]\nsetup = \"exit 3\"\n{PASSING}");
    let fixture = Fixture::new(&FakeAgent::new(), &config);
    let _stop = StopDaemon(&fixture.home);

    fixture.nook(&["run", "a prompt", "--wait"], 5);

    fixture.assert_status(1, Error, "setup exited with code 3");
    fixture.assert_caused("setup_fails");
}

#[test]
fn a_file_to_copy_is_missing() {
    let config = format!("[worktree]\ncopy = [\".env\"]\n{PASSING}");
    let fixture = Fixture::new(&FakeAgent::new(), &config);
    let _stop = StopDaemon(&fixture.home);

    fixture.nook(&["run", "a prompt", "--wait"], 5);

    fixture.assert_status(
        1,
        Error,
        ".env is listed in worktree.copy of nook.toml or ~/.nook/nook.toml but is missing from the repository",
    );
    assert_eq!(fixture.process_groups(), Vec::<u32>::new());
}

#[test]
fn the_agent_changes_a_git_setting() {
    let set = Step::git(&["config", "core.hooksPath", "/nowhere"]);
    let agent = FakeAgent::new().step(set);
    let fixture = Fixture::new(&agent, PASSING);
    let _stop = StopDaemon(&fixture.home);

    fixture.nook(&["run", "a prompt", "--wait"], 5);

    fixture.assert_status(
        1,
        Error,
        "refs or Git settings outside the task branch changed while the task ran: \
         config core.hookspath changed",
    );
    fixture.assert_caused("the_agent_changes_a_git_setting");
}

/// The name shows as `gpj.exe` in a terminal that follows the character.
#[test]
fn a_name_that_the_agent_chose_cannot_control_the_terminal() {
    let branch = Step::git(&["branch", "\u{202e}exe.jpg"]);
    let fixture = Fixture::new(&FakeAgent::new().step(branch), PASSING);
    let _stop = StopDaemon(&fixture.home);

    let waited = fixture.nook(&["run", "a prompt", "--wait"], 6);
    let listed = fixture.nook(&["status"], 0);

    for output in [waited, listed] {
        let text = String::from_utf8(output.stdout).expect("the output is UTF-8");
        assert!(text.contains("refs/heads/\\u{202e}exe.jpg"), "{text}");
    }
}

#[test]
fn the_agent_leaves_the_task_branch() {
    let detach = Step::git(&["checkout", "--quiet", "--detach"]);
    let agent = FakeAgent::new().step(detach);
    let fixture = Fixture::new(&agent, PASSING);
    let _stop = StopDaemon(&fixture.home);

    fixture.nook(&["run", "a prompt", "--wait"], 5);

    fixture.assert_status(
        1,
        Error,
        "could not commit the changes: the worktree is on a detached HEAD, \
         not on the task's branch \"nook/1\"",
    );
    fixture.assert_caused("the_agent_leaves_the_task_branch");
}

#[test]
fn a_check_cannot_be_started() {
    // The second check has no worktree that could match the commit.
    let config = "[[gate]]\nname = \"remove\"\ncommand = 'rm -rf \"$PWD\"'\n\
                  [[gate]]\nname = \"test\"\ncommand = \"true\"\n";
    let fixture = Fixture::new(&FakeAgent::new(), config);
    let _stop = StopDaemon(&fixture.home);

    fixture.nook(&["run", "a prompt", "--wait"], 5);

    let reason = format!(
        "could not run the check \"test\": git read-tree --reset {} failed: \
         fatal: cannot change to '{}': No such file or directory",
        fixture.repo.head(),
        fixture.worktree(1).display()
    );
    fixture.assert_status(1, Error, &reason);
    fixture.assert_caused("a_check_cannot_be_started");
}

#[test]
fn queued_tasks_start_or_are_cancelled() {
    let agent = FakeAgent::new()
        .write("ready", "")
        .step(Step::WaitForFile(PathBuf::from("go")));
    let fixture = Fixture::new(&agent, PASSING);
    let _stop = StopDaemon(&fixture.home);
    for _ in 0..3 {
        fixture.nook(&["run", "a prompt"], 0);
    }
    fixture.wait_until_ready(1);
    fixture.assert_status(1, Running, "the worktree is ready");
    for id in [2, 3] {
        fixture.assert_status(id, Queued, "waiting for one of 1 slots");
    }

    fixture.nook(&["task", "clean", "2"], 0);
    fixture.assert_status(2, Cleaned, "cancelled before it started");
    fixture.assert_status(3, Queued, "waiting for one of 1 slots");

    for id in [1, 3] {
        fixture.wait_until_ready(id);
        fs::write(fixture.worktree(id).join("go"), "").expect("the gate should open");
        fixture.wait_for_state(id, Passed);
        fixture.assert_status(id, Passed, "every check passed");
    }
    assert!(!fixture.worktree(2).exists(), "task 2 never started");
    fixture.assert_caused("queued_tasks_start_or_are_cancelled");
}

#[test]
fn tasks_wait_for_others() {
    let config = format!("interactive_args = [\"{{prompt}}\"]\n{PASSING}");
    let fixture = Fixture::new(&FakeAgent::new(), &config);
    let _stop = StopDaemon(&fixture.home);
    // Task 3 starts with the files of task 1, so each adds one of its own.
    let script = format!(
        "#!/bin/sh\nset -eu\n: > \"added-${{PWD##*/}}\"\n: > ready\n{}\n",
        wait_until_exists("go")
    );
    write_executable(&fixture.home.path().join("agent.sh"), &script);
    let go = |id| {
        fixture.wait_until_ready(id);
        fs::write(fixture.worktree(id).join("go"), "").expect("the gate should open");
    };
    fixture.nook(&["run", "a prompt"], 0);
    fixture.nook(&["run", "a prompt"], 0);
    for _ in 3..=5 {
        fixture.nook(&["run", "a prompt", "--after", "1"], 0);
    }
    fixture.nook(&["task", "clean", "4"], 0);
    fixture.assert_status(4, Cleaned, "cancelled before it started");
    fixture.nook(&["task", "drop", "5"], 0);
    fixture.assert_status(5, Dropped, "dropped by the user");
    fixture.assert_status(3, Waiting, "a task that it needs is not done");

    // Task 2 gets the slot, so that 3 is queued until somebody talks about 1. The agent
    // finds its file `go`, and changes nothing.
    go(1);
    fixture.wait_until_ready(2);
    fixture.assert_status(3, Queued, "every task that it needs is done");
    let task = TaskId::new(1).expect("it is not 0");
    let project = project();
    fixture.request(&Request::StartConversation { project, task });
    fixture.wait_for_state(1, Passed);
    fixture.assert_status(3, Queued, "every task that it needs is done");

    go(2);
    go(3);
    fixture.wait_for_state(3, Passed);
    fixture.assert_caused("tasks_wait_for_others");
}

#[test]
fn tasks_that_conflict_keep_another_from_starting() {
    let answer = |text| FakeAgent::new().write("answer", text);
    let fixture = Fixture::new(&answer("one\n"), PASSING);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--wait"], 0);
    let _ = answer("two\n").write_to(fixture.home.path());
    fixture.nook(&["run", "a prompt", "--wait"], 0);
    let _ = answer("three\n").write_to(fixture.home.path());

    fixture.nook(&["run", "a prompt", "--after", "1", "--after", "2"], 0);

    fixture.wait_for_state(3, Waiting);
    let says = "the changes of task 1 and task 2 conflict in answer";
    fixture.assert_status(3, Waiting, says);
    let shown = |args: &[&str]| {
        String::from_utf8(fixture.nook(args, 0).stdout).expect("the output is UTF-8")
    };
    let list = shown(&["status"]);
    assert!(list.contains(&format!("{says} · needs you\n")), "{list}");
    let details = shown(&["status", "3"]);
    let helps = "\nwhat you can do, with what helps best first\n  \
                 by hand                           \
                 correct task 1 or task 2, and this one starts by itself\n  \
                 nook task change 3 --not-after 1  starts it without the changes of task 1\n  \
                 nook task change 3 --not-after 2  starts it without the changes of task 2\n  \
                 nook task drop 3                  gives the task up, and keeps its branch\n";
    assert!(details.contains(helps), "{details}");

    // Another change does not solve it.
    let changed = shown(&["task", "change", "3", "--priority", "urgent"]);
    assert_eq!(
        changed,
        format!("changed task 3, which waits because {says}\n")
    );
    let changed = shown(&["task", "prompt", "3", "another prompt"]);
    assert_eq!(
        changed,
        format!("changed what task 3 is asked, which waits because {says}\n")
    );

    fixture.nook(&["task", "change", "3", "--not-after", "1"], 0);

    fixture.wait_for_state(3, Passed);
    let start = &fixture.details(3)["start"];
    assert_eq!(start["contains"], serde_json::json!([2]));
    assert_eq!(start["commit"], fixture.details(2)["commit"]);
    let details = shown(&["status", "3"]);
    assert!(
        details.contains(" with the changes of task 2\n"),
        "{details}"
    );
    fixture.assert_caused("tasks_that_conflict_keep_another_from_starting");
}

#[test]
fn tasks_get_the_new_changes_of_an_earlier_one() {
    // Task 3 fails, and 7 keeps the only slot.
    let config = r#"args = ["{prompt}"]
[worktree]
setup = 'test $NOOK_TASK_ID != 7 || exec {waiting}'
[[gate]]
name = "test"
command = "test $NOOK_TASK_ID != 3"
"#;
    let answer = |text| FakeAgent::new().write("answer", text);
    let fixture = Fixture::new(&answer("one\n"), config);
    let _stop = StopDaemon(&fixture.home);
    let shown = |args: &[&str]| {
        String::from_utf8(fixture.nook(args, 0).stdout).expect("the output is UTF-8")
    };
    let after = |more: &[&str], code| {
        let run = [&["run", "a prompt", "--wait", "--after", "1"], more].concat();
        fixture.nook(&run, code);
    };
    let outside = ["--scope", "src/**"];
    fixture.nook(&["run", "a prompt", "--wait"], 0);
    let _ = FakeAgent::new()
        .write("added", "x\n")
        .write_to(fixture.home.path());
    after(&[], 0);
    after(&[], 4);
    after(&outside, 6);
    let _ = answer("other\n").write_to(fixture.home.path());
    after(&outside, 6);
    after(&outside, 6);
    let list = shown(&["status"]);
    let waits = "every check passed · it waits for the merge of task 1\n";
    assert!(list.contains(waits), "{list}");
    let commit = |id| {
        fixture
            .repo
            .git(&["rev-parse", "--short=8", &format!("nook/{id}")])
    };
    let old = commit(1);

    let _ = answer("two\n").write_to(fixture.home.path());
    fixture.nook(&["task", "drop", "1"], 0);
    fixture.nook(&["task", "retry", "1"], 0);
    fixture.wait_for_state(1, Passed);

    let new = commit(1);
    let changed = format!("task 1 has commit {new} now, and this one has its commit {old}");
    let list = shown(&["status"]);
    assert!(
        list.contains(&format!("every check passed · {changed}\n")),
        "{list}"
    );
    for id in ["2", "3", "4"] {
        let details = shown(&["status", id]);
        assert!(details.contains(&changed), "{details}");
    }
    for (id, state) in [(2, Passed), (3, Failed), (4, NeedsReview)] {
        let said = shown(&["task", "update", &id.to_string()]);
        assert_eq!(
            said,
            format!("updated task {id}, and its checks run again\n")
        );
        fixture.wait_for_state(id, state);
        assert_eq!(
            fixture.details(id)["start"]["commit"],
            fixture.details(1)["commit"]
        );
    }
    let details = shown(&["status", "2"]);
    assert!(!details.contains("now, and this one"), "{details}");
    for id in ["5", "6"] {
        let refused = fixture.nook(&["task", "update", id], 1);
        let why = String::from_utf8(refused.stderr).expect("the output is UTF-8");
        let conflict =
            format!("the last changes of task 1 conflict with those of task {id} in answer");
        assert!(why.contains(&conflict), "{why}");
    }
    assert_eq!(fixture.fix(5), Preparing);
    fixture.wait_for_state(5, NeedsReview);
    fixture.nook(&["run", "a prompt"], 0);
    fixture.wait_until_ready(7);
    assert_eq!(fixture.fix(6), Queued);

    fixture.assert_caused("tasks_get_the_new_changes_of_an_earlier_one");
}

/// Starts a task and returns the `nook run --wait` that waits for it, once a
/// [`waiting`] script runs in `state`.
fn run_until_waiting(fixture: &Fixture, state: TaskState) -> Child {
    let nook = fixture
        .command(&["run", "a prompt", "--wait"])
        .spawn()
        .expect("nook should run");
    fixture.wait_until_ready(1);
    // The daemon records a process group just after it has started it, and
    // crash recovery stops only a recorded one.
    wait_until(LONG, || {
        let groups = fixture.process_groups();
        match groups.last() {
            Some(&last) if !live_processes_in_group(last).is_empty() => Ok(()),
            _ => Err(groups),
        }
    });
    assert_eq!(fixture.status(1).0, state.as_str());
    nook
}

const SETUP_WAITS: &str = "[worktree]\nsetup = \"{waiting}\"\n\
                           [[gate]]\nname = \"test\"\ncommand = \"true\"\n";
const CHECK_WAITS: &str = "[[gate]]\nname = \"test\"\ncommand = \"{waiting}\"\n";

/// Interrupts `nook run --wait` while the task is in `state`.
fn assert_interrupted(test: &str, agent: &FakeAgent, config: &str, state: TaskState, reason: &str) {
    let fixture = Fixture::new(agent, config);
    let _stop = StopDaemon(&fixture.home);
    let nook = run_until_waiting(&fixture, state);

    let pid = Pid::from_raw(nook.id().cast_signed()).expect("the pid is valid");
    kill_process(pid, Signal::INT).expect("SIGINT should be sent");
    let output = nook.wait_with_output().expect("nook should finish");

    assert_eq!(output.status.code(), Some(5), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(reason), "{stdout}");
    fixture.assert_status(1, Error, reason);
    fixture.assert_no_process_left();
    fixture.assert_caused(test);
}

#[test]
fn setup_is_interrupted() {
    assert_interrupted(
        "setup_is_interrupted",
        &FakeAgent::new(),
        SETUP_WAITS,
        Preparing,
        "setup was interrupted by the user",
    );
}

#[test]
fn the_agent_is_interrupted() {
    assert_interrupted(
        "the_agent_is_interrupted",
        &waiting(),
        PASSING,
        Running,
        "the agent was interrupted by the user",
    );
}

#[test]
fn a_check_is_interrupted() {
    assert_interrupted(
        "a_check_is_interrupted",
        &FakeAgent::new(),
        CHECK_WAITS,
        Verifying,
        "the check \"test\" was interrupted by the user",
    );
}

/// Kills the daemon while the task is in `state`. The next command starts a
/// new daemon, which recovers the task.
fn assert_recovered(test: &str, agent: &FakeAgent, config: &str, state: TaskState) {
    let fixture = Fixture::new(agent, config);
    let _stop = StopDaemon(&fixture.home);
    let nook = run_until_waiting(&fixture, state);
    let daemon = pid_in_lock(&fixture.home).expect("a daemon should run");

    kill_process(daemon, Signal::KILL).expect("SIGKILL should be sent");
    wait_until(LONG, || {
        (!is_alive(daemon)).then_some(()).ok_or("still alive")
    });
    let output = nook.wait_with_output().expect("nook should finish");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let orphans = *fixture.process_groups().last().expect("a group started");
    assert_ne!(live_processes_in_group(orphans), Vec::<u32>::new());

    fixture.assert_status(1, Error, "daemon stopped unexpectedly");
    assert_ne!(pid_in_lock(&fixture.home), Some(daemon));
    fixture.assert_no_process_left();
    fixture.assert_caused(test);
}

#[test]
fn the_daemon_crashes_during_setup() {
    assert_recovered(
        "the_daemon_crashes_during_setup",
        &FakeAgent::new(),
        SETUP_WAITS,
        Preparing,
    );
}

#[test]
fn the_daemon_crashes_while_the_agent_runs() {
    assert_recovered(
        "the_daemon_crashes_while_the_agent_runs",
        &waiting(),
        PASSING,
        Running,
    );
}

/// A project whose check passes once there is a file at the path that is returned too.
fn check_waits_for_a_file() -> (Fixture, PathBuf) {
    let home = TempHome::new();
    let go = home.path().join("go");
    let waits = wait_until_exists(&format!("'{}'", go.display()));
    let config = format!("[[gate]]\nname = \"test\"\ncommand = '''touch ready; {waits}'''\n");
    // Git does not see what the check leaves in the worktree.
    let agent = FakeAgent::new().write(".gitignore", "ready\n");
    let agent = agent.write_to(home.path());
    (Fixture::with_command(home, agent.path(), &config), go)
}

/// Starts task 1 and kills the daemon during its check.
fn kill_during_the_check(fixture: &Fixture) {
    let nook = run_until_waiting(fixture, Verifying);
    let daemon = pid_in_lock(&fixture.home).expect("a daemon should run");
    kill_process(daemon, Signal::KILL).expect("SIGKILL should be sent");
    wait_until(LONG, || {
        (!is_alive(daemon)).then_some(()).ok_or("still alive")
    });
    let output = nook.wait_with_output().expect("nook should finish");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
}

#[test]
fn the_daemon_crashes_during_a_check() {
    let (fixture, go) = check_waits_for_a_file();
    let _stop = StopDaemon(&fixture.home);
    kill_during_the_check(&fixture);
    let commit = fixture.repo.git(&["rev-parse", "nook/1"]);
    let why = "daemon stopped unexpectedly, so the checks run again on the same commit (1 of 3)";

    fixture.assert_status(1, Verifying, why);
    fs::write(&go, "").expect("the file should be written");
    fixture.wait_for_state(1, Passed);

    let details = fixture.details(1);
    assert_eq!(details["runs"], 1);
    assert_eq!(details["commit"], commit);
    assert_eq!(fixture.repo.git(&["rev-parse", "nook/1"]), commit);
    fixture.assert_no_process_left();
    fixture.assert_caused("the_daemon_crashes_during_a_check");
}

#[test]
fn the_daemon_crashes_during_a_check_and_the_commit_is_gone() {
    let (fixture, _) = check_waits_for_a_file();
    let _stop = StopDaemon(&fixture.home);
    kill_during_the_check(&fixture);
    let commit = fixture.repo.git(&["rev-parse", "nook/1"]);
    let branch = ["update-ref", "-d", "refs/heads/nook/1"];
    fixture.repo.git(&branch);

    let gone = format!("the branch \"nook/1\" or its commit {commit} is gone");
    let reason = format!("daemon stopped unexpectedly; {gone}");
    fixture.assert_status(1, Error, &reason);
    fixture.assert_no_process_left();
    fixture.assert_caused("the_daemon_crashes_during_a_check_and_the_commit_is_gone");
}

/// Makes the event store of the project refuse every transition from a state
/// until [`Refusal::end`].
struct Refusal(rusqlite::Connection);

impl Refusal {
    fn of_transitions_from(fixture: &Fixture, state: TaskState) -> Self {
        let nook = NookDir::new(fixture.home.nook_dir());
        // Creates the database if no daemon has done so yet.
        drop(EventStore::create(&nook, &project()).expect("the store should open"));
        let connection = rusqlite::Connection::open(nook.database(&project()))
            .expect("the database should open");
        connection
            .execute_batch(&format!(
                "CREATE TRIGGER refusal BEFORE INSERT ON events
                 WHEN NEW.kind = 'state_changed' AND NEW.data ->> 'from' = '{state}'
                 BEGIN SELECT RAISE(ABORT, 'refused by the test'); END"
            ))
            .expect("the trigger should be created");
        Self(connection)
    }

    fn end(self) {
        self.0
            .execute_batch("DROP TRIGGER refusal")
            .expect("the trigger should be dropped");
    }
}

/// Waits until the daemon has logged `message`.
fn wait_for_log(fixture: &Fixture, message: &str) {
    let path = NookDir::new(fixture.home.nook_dir()).daemon_log();
    wait_until(LONG, || {
        let log = fs::read_to_string(&path).unwrap_or_default();
        if log.contains(message) {
            Ok(())
        } else {
            Err(log)
        }
    });
}

/// Makes the store refuse to record that task 1 leaves `state`, so neither the
/// next state nor Error can be recorded, and then lets it work again.
fn assert_ends_once_the_store_works(state: TaskState) {
    // Every step leaves a process behind.
    let agent = FakeAgent::new().step(Step::Background(vec![Step::WaitForFile(PathBuf::from(
        "never",
    ))]));
    let config = format!(
        "[worktree]\nsetup = \"true\"\n[[gate]]\nname = \"test\"\ncommand = \"{} &\"\n",
        run_until_stopped()
    );
    let fixture = Fixture::new(&agent, &config);
    let _stop = StopDaemon(&fixture.home);
    let refusal = Refusal::of_transitions_from(&fixture, state);
    let mut waiting = fixture
        .command(&["run", "a prompt", "--wait"])
        .spawn()
        .expect("nook should run");
    wait_for_log(&fixture, "could not record how the task ended");
    fixture.nook(&["run", "a prompt"], 0);
    assert_eq!(fixture.status(1).0, state.as_str());
    fixture.assert_status(2, Queued, "waiting for one of 1 slots");
    let exited = waiting.try_wait().expect("nook should be a child");
    assert_eq!(exited, None, "the client should still wait");
    let daemon = pid_in_lock(&fixture.home);

    refusal.end();

    wait_until(LONG, || {
        let exited = waiting.try_wait().expect("nook should be a child");
        exited.ok_or("the client still waits")
    });
    let output = waiting.wait_with_output().expect("nook should finish");
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("refused by the test"), "{stdout}");
    let (ended, reason) = fixture.status(1);
    assert_eq!(ended, Error.as_str());
    assert!(reason.contains("refused by the test"), "{reason}");
    let is_by_user =
        |event: &Event| matches!(event, Event::StateChanged(change) if change.interrupted);
    assert!(!fixture.events().iter().any(is_by_user));
    fixture.wait_for_state(2, NeedsReview);
    fixture.assert_no_process_left();
    assert_eq!(pid_in_lock(&fixture.home), daemon);
}

#[test]
fn a_preparing_task_ends_once_the_store_works() {
    assert_ends_once_the_store_works(Preparing);
}

#[test]
fn a_running_task_ends_once_the_store_works() {
    assert_ends_once_the_store_works(Running);
}

#[test]
fn a_verifying_task_ends_once_the_store_works() {
    assert_ends_once_the_store_works(Verifying);
}

#[test]
fn a_queued_task_starts_once_the_store_works() {
    let agent = FakeAgent::new()
        .write("ready", "")
        .step(Step::WaitForFile(PathBuf::from("go")));
    let fixture = Fixture::new(&agent, PASSING);
    let _stop = StopDaemon(&fixture.home);
    for _ in 0..2 {
        fixture.nook(&["run", "a prompt"], 0);
    }
    fixture.wait_until_ready(1);
    let refusal = Refusal::of_transitions_from(&fixture, Queued);
    fs::write(fixture.worktree(1).join("go"), "").expect("the gate should open");
    wait_for_log(&fixture, "could not start the queued tasks of the project");
    fixture.assert_status(1, Passed, "every check passed");
    fixture.assert_status(2, Queued, "waiting for one of 1 slots");

    refusal.end();

    fixture.wait_until_ready(2);
}
