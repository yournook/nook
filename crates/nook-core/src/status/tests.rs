use std::fs;
use std::path::PathBuf;
use std::slice;
use std::time::{Duration, UNIX_EPOCH};

use nook_test_support::TempHome;

use super::UnfinishedState::{self, DidNotRun, Running, Stopped, ToCome, Waiting};
use super::{OperationsLog, StartedAt, TaskDetails, details};
use crate::activity::Activity;
use crate::config::OnFail::{self, Fail, Review};
use crate::config::RiskLevel;
use crate::event::{
    AgentNote, CheckOutcome, CheckResult, CheckStarted, CheckWaiting, ChecksPlanned,
    CommitRecorded, Decider, Decision, DiffSummary, IssueOpened, LeftProcess, NoteIssue, OtherTask,
    PlannedCheck, ProcessesLeft, RefChange, RefsChanged, Retry, Risk, Signal, SignalKind,
    SignalsFound, StateChanged, TaskCreated, Verdict, WaitsFor,
};
use crate::fix::{self, Fault};
use crate::logging::logged;
use crate::operation;
use crate::paths::NookDir;
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use crate::task_log;
use crate::transition::Trigger;

/// A task in the project `app` whose events and log files are written step
/// by step.
struct Fixture {
    _home: TempHome,
    store: EventStore,
    task: Task,
    logs: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let project = "app".parse().unwrap();
        let mut store = EventStore::create(&nook, &project).unwrap();
        let created = TaskCreated::new(
            Trigger::Run,
            "nook/1".to_owned(),
            PathBuf::from("/w"),
            "run".to_owned(),
        );
        let created = TaskCreated {
            agent: Some("plain".to_owned()),
            ..created.unwrap()
        };
        let task = store.create_task(|_| created).unwrap();
        let logs = nook.task_logs(&project, task.id);
        Self {
            _home: home,
            store,
            task,
            logs,
        }
    }

    fn change(&mut self, trigger: Trigger) {
        let change = StateChanged::new(self.task.state, trigger, "test".to_owned());
        self.task = self
            .store
            .change_state(self.task.id, change.unwrap())
            .unwrap();
    }

    /// Starts check `number` of `total` called `name` and, unless `ends` is
    /// `None`, ends it, and writes its logs in the directory of `run`.
    fn check(&mut self, run: u32, number: u32, name: &str, ends: Option<CheckOutcome>) {
        self.starts(number, name);
        if let Some(outcome) = ends {
            self.ends(name, OnFail::Fail, outcome);
        }
        self.write_logs(run, number);
    }

    fn plan(&mut self, gates: &[(&str, OnFail)]) {
        let checks = gates.iter().map(|&(name, on_fail)| PlannedCheck {
            name: name.to_owned(),
            on_fail,
        });
        let planned = ChecksPlanned {
            checks: checks.collect(),
        };
        self.store
            .record_checks_planned(self.task.id, planned)
            .unwrap();
    }

    fn starts(&mut self, number: u32, name: &str) {
        let started = CheckStarted {
            name: name.to_owned(),
            number,
            total: 2,
        };
        self.store
            .record_check_started(self.task.id, started)
            .unwrap();
    }

    fn ends(&mut self, name: &str, on_fail: OnFail, outcome: CheckOutcome) {
        let result = CheckResult {
            name: name.to_owned(),
            on_fail,
            outcome,
            exit_code: Some(0),
            duration: Duration::ZERO,
            commit: "c0ffee".to_owned(),
            config_commit: "c0f1".to_owned(),
            env_hash: "e1".to_owned(),
            timeout: Duration::from_secs(60),
            taken_from: None,
            went_on: false,
        };
        self.store.record_check(self.task.id, result).unwrap();
    }

    fn write_logs(&self, run: u32, number: u32) {
        // Where the checks that run now write them.
        let history = self.store.history(self.task.id).unwrap();
        let dir = if run == history.run() {
            history.check_logs(&self.logs)
        } else {
            task_log::run_dir(&self.logs, run)
        };
        fs::create_dir_all(&dir).unwrap();
        let step = task_log::check_step(number as usize);
        for stream in ["stdout", "stderr"] {
            fs::write(dir.join(format!("{step}.{stream}")), "").unwrap();
        }
    }

    fn signal(&mut self, detail: &str) {
        let signals = vec![Signal {
            kind: SignalKind::NoGate,
            subject: None,
            detail: detail.to_owned(),
        }];
        let found = SignalsFound { signals };
        self.store.record_signals(self.task.id, found).unwrap();
    }

    /// Starts another run of the agent.
    fn retry(&mut self, trigger: Trigger, to: TaskState, interactive: bool) {
        let change = StateChanged::new(self.task.state, trigger, "test".to_owned());
        let change = StateChanged {
            to,
            retry: Some(Retry {
                prompt: None,
                agent: "plain".to_owned(),
                interactive,
                fix: Vec::new(),
            }),
            ..change.unwrap()
        };
        self.task = self.store.change_state(self.task.id, change).unwrap();
    }

    /// Ends a conversation in which nothing happened.
    fn go_back(&mut self) {
        let stop = self.store.history(self.task.id).unwrap().stopped.unwrap();
        let back = StateChanged::back_to(stop.change);
        self.task = self.store.change_state(self.task.id, back).unwrap();
    }

    fn decide(&mut self, verdict: Verdict) {
        let decision = Decision {
            by: Decider::User,
            commit: "c0ffee".to_owned(),
            verdict,
        };
        let change = StateChanged::decided(self.task.state, decision).unwrap();
        self.task = self.store.change_state(self.task.id, change).unwrap();
    }

    /// Writes what the agent of `run` printed.
    fn agent_says(&self, run: u32, text: &str) {
        let dir = task_log::run_dir(&self.logs, run);
        fs::create_dir_all(&dir).unwrap();
        fs::write(task_log::agent_stdout(&dir), text).unwrap();
    }

    fn details(&self) -> TaskDetails {
        details(&self.store, &self.logs, self.task.id).unwrap()
    }
}

/// The step, run, name, and whether it has ended, of each log.
fn logs(details: &TaskDetails) -> Vec<(&str, u32, &str, bool)> {
    let logs = details.logs.iter();
    logs.map(|log| (&*log.step, log.run, &*log.name, log.ended))
        .collect()
}

/// The conversation of the first agent was gone, so what the second one leaves is compared with
/// its own start.
#[test]
fn what_was_pulled_since_each_start_of_a_run_is_there_once() {
    let moved = |name: &str, old: &str, new: &str| RefChange {
        name: name.to_owned(),
        old: Some(old.to_owned()),
        new: Some(new.to_owned()),
    };
    let mut fixture = Fixture::new();
    let mut find = |changes: &[&RefChange], pulled: &[&RefChange]| {
        let found = RefsChanged {
            changes: changes.iter().copied().cloned().collect(),
            pulled: pulled.iter().copied().cloned().collect(),
            ..RefsChanged::default()
        };
        let recorded = fixture.store.record_refs_changed(fixture.task.id, found);
        recorded.unwrap();
        fixture.details().pulled
    };
    let (main, develop) = (moved("main", "a", "b"), moved("develop", "a", "b"));
    assert_eq!(find(&[], &[&main]), slice::from_ref(&main));
    assert_eq!(find(&[], &[&develop]), [main.clone(), develop]);

    // Both were pulled once more while the checks ran.
    let (further, again) = (moved("develop", "a", "c"), moved("main", "b", "c"));
    let all = [main.clone(), further.clone(), again.clone()];
    assert_eq!(find(&[], &[&further, &again]), all);

    // A commit on top of a pull is a signal instead.
    let committed = moved("develop", "a", "d");
    assert_eq!(find(&[&committed], &[&again]), [main, again]);
}

#[test]
fn a_setup_that_runs_again_has_ended_only_once_its_run_has_gone_on() {
    let mut fixture = Fixture::new();
    let write_setup = |fixture: &Fixture, run| {
        let dir = task_log::run_dir(&fixture.logs, run);
        fs::create_dir_all(&dir).unwrap();
        for stream in ["stdout", "stderr"] {
            fs::write(dir.join(format!("setup.{stream}")), "").unwrap();
        }
    };
    let setup_ended = |fixture: &Fixture| {
        let mut logs = fixture.details().logs.into_iter();
        logs.rfind(|log| log.name == "setup").unwrap().ended
    };
    fixture.change(Trigger::PreparationSucceeded);
    fixture.change(Trigger::AgentSucceeded);
    fixture.change(Trigger::CheckFailed);

    fixture.change(Trigger::Recheck);
    write_setup(&fixture, 2);
    assert!(!setup_ended(&fixture), "it runs in a recheck");
    fixture.plan(&[("test", Fail)]);
    assert!(setup_ended(&fixture), "the checks come next");
    fixture.change(Trigger::ChecksRestarted);
    assert!(setup_ended(&fixture), "only the checks begin again");
    fixture.change(Trigger::CheckFailed);

    fixture.change(Trigger::Recheck);
    write_setup(&fixture, 3);
    fixture.change(Trigger::ChecksRestarted);
    assert!(!setup_ended(&fixture), "it was interrupted and runs again");
    fixture.change(Trigger::CheckFailed);

    fixture.retry(Trigger::Talk, TaskState::Running, true);
    write_setup(&fixture, 4);
    assert!(!setup_ended(&fixture), "it runs before a conversation");
    fixture.agent_says(4, "");
    assert!(setup_ended(&fixture), "the agent runs");
    fixture.change(Trigger::AgentFailed);

    fixture.change(Trigger::Recheck);
    write_setup(&fixture, 5);
    fixture.change(Trigger::CheckFailed);
    assert!(setup_ended(&fixture), "it failed");
}

#[test]
fn a_gate_runs_since_its_log_was_created() {
    let mut fixture = Fixture::new();
    fixture.change(Trigger::PreparationSucceeded);
    fixture.agent_says(1, "");
    assert_eq!(fixture.details().gate_runs_since, None, "the agent runs");
    fixture.change(Trigger::AgentSucceeded);
    fixture.check(1, 1, "fmt", Some(CheckOutcome::Passed));
    assert_eq!(fixture.details().gate_runs_since, None, "it has ended");

    fixture.check(1, 2, "test", None);
    let file = fs::metadata(fixture.logs.join("check-2.stdout")).unwrap();
    assert_eq!(fixture.details().gate_runs_since, file.created().ok());
}

#[test]
fn checks_that_a_restarted_daemon_runs_again_start_clean_and_have_logs_of_their_own() {
    use CheckOutcome::{Failed, Passed};

    for run in [1, 2] {
        let mut fixture = Fixture::new();
        fixture.change(Trigger::PreparationSucceeded);
        fixture.agent_says(1, "done");
        fixture.change(Trigger::AgentSucceeded);
        let in_run = |step: &str| task_log::step_id(run, step);
        if run == 2 {
            fixture.change(Trigger::CheckFailed);
            fixture.change(Trigger::Recheck);
        }
        fixture.plan(&[("lint", Fail), ("test", Fail), ("mutants", Review)]);
        fixture.check(run, 1, "lint", Some(Failed));
        fixture.check(run, 2, "test", None);
        fixture.signal("from the interrupted checks");
        let left = |step: &str| ProcessesLeft {
            step: step.to_owned(),
            processes: Vec::new(),
        };
        let id = fixture.task.id;
        fixture
            .store
            .record_processes_left(id, left("check-2"))
            .unwrap();

        fixture.change(Trigger::ChecksRestarted);
        let agent = ("agent", 1, "agent", true);
        let details = fixture.details();
        assert_eq!(details.checks, []);
        assert_eq!(details.unfinished_checks, []);
        assert_eq!(details.signals, []);
        assert_eq!(logs(&details), [agent]);
        assert_eq!(details.runs, run);

        // The settings can have changed, and the first check passes now.
        fixture.plan(&[("lint", Fail), ("test", Fail)]);
        fixture.check(run, 1, "lint", Some(Passed));
        let (first, second) = (in_run("pass-2/check-1"), in_run("pass-2/check-2"));
        let details = fixture.details();
        let steps: Vec<_> = details.checks.iter().map(|check| &check.step).collect();
        assert_eq!(steps, [&first]);
        let unfinished: Vec<_> = { details.unfinished_checks.iter() }
            .map(|check| (&*check.step, &*check.name, check.state))
            .collect();
        assert_eq!(unfinished, [(&*second, "test", ToCome)]);
        assert_eq!(logs(&details), [agent, (&*first, run, "lint", true)]);
        let log = details.logs.last().unwrap();
        let run_dir = task_log::run_dir(&fixture.logs, run);
        assert_eq!(log.stdout, run_dir.join("pass-2/check-1.stdout"));

        fixture.starts(2, "test");
        fixture
            .store
            .record_processes_left(id, left("check-2"))
            .unwrap();
        fixture.ends("test", Fail, Failed);
        fixture.write_logs(run, 2);
        // Those of the interrupted checks are still there.
        assert!(run_dir.join("check-2.stdout").exists());
        fs::write(run_dir.join("teardown.stdout"), "").unwrap();
        fixture.change(Trigger::CheckFailed);
        let details = fixture.details();
        assert_eq!(
            logs(&details),
            [
                agent,
                (&*first, run, "lint", true),
                (&*second, run, "test", true),
                (&*in_run("teardown"), run, "teardown", false),
            ]
        );
        let left: Vec<_> = details.left_running.iter().map(|left| &left.step).collect();
        assert_eq!(left, [&in_run("check-2"), &second]);
        // Only the gate that failed in the last pass is to be fixed.
        let gate = Fault::GateNotPassed {
            name: "test".to_owned(),
        };
        assert_eq!(fix::plan(&details, 0, 0).unwrap().faults(), [gate]);
    }
}

#[test]
fn a_teardown_has_ended_once_the_task_is_closed_and_is_not_the_check_that_was_interrupted() {
    let mut fixture = Fixture::new();
    fixture.change(Trigger::PreparationSucceeded);
    fixture.change(Trigger::AgentSucceeded);
    fixture.starts(1, "test");
    fixture.change(Trigger::DaemonCrashed);
    fs::create_dir_all(&fixture.logs).unwrap();
    for stream in ["stdout", "stderr"] {
        fs::write(fixture.logs.join(format!("teardown.{stream}")), "").unwrap();
    }
    let left = ProcessesLeft {
        step: "teardown".to_owned(),
        processes: Vec::new(),
    };
    let recorded = fixture.store.record_processes_left(fixture.task.id, left);
    recorded.unwrap();

    let details = fixture.details();
    assert_eq!(logs(&details), [("teardown", 1, "teardown", false)]);
    assert_eq!(details.left_running[0].name, "teardown");

    fixture.change(Trigger::Drop);
    let details = fixture.details();
    assert_eq!(logs(&details), [("teardown", 1, "teardown", true)]);
}

/// Two setups can run in one run, with one log.
#[test]
fn what_a_step_left_running_is_one_entry_also_if_it_was_recorded_twice() {
    let mut fixture = Fixture::new();
    let left = |fixture: &mut Fixture, pid| {
        let process = LeftProcess {
            pid,
            command: "server".to_owned(),
            started: None,
        };
        let left = ProcessesLeft {
            step: "setup".to_owned(),
            processes: vec![process],
        };
        let recorded = fixture.store.record_processes_left(fixture.task.id, left);
        recorded.unwrap();
    };
    left(&mut fixture, 41);
    left(&mut fixture, 42);
    // As two daemons after a crash can do it.
    left(&mut fixture, 41);
    fixture.change(Trigger::PreparationFailed);
    fixture.retry(Trigger::Retry, TaskState::Preparing, false);
    left(&mut fixture, 43);

    let entries = fixture.details().left_running.into_iter();
    let entries: Vec<_> = entries
        .map(|left| {
            let ids: Vec<_> = left.processes.iter().map(|process| process.pid).collect();
            (left.step, ids)
        })
        .collect();
    let expected = [("setup", vec![41, 42]), ("run-2/setup", vec![43])];
    assert_eq!(entries, expected.map(|(step, ids)| (step.to_owned(), ids)));
}

#[test]
fn a_start_names_the_tasks_whose_changes_it_has_if_there_are_any() {
    let described = |contains: &[u64]| {
        let contains = contains.iter().map(|&id| TaskId::new(id).unwrap());
        let start = StartedAt {
            commit: "1f3c5a7d9b".to_owned(),
            contains: contains.collect(),
        };
        start.describe()
    };
    assert_eq!(described(&[]), None);
    let both = "1f3c5a7 with the changes of task 1, task 2";
    assert_eq!(described(&[1, 2]).as_deref(), Some(both));
}

#[test]
fn each_run_has_the_last_message_and_the_note_of_its_agent() {
    let mut fixture = Fixture::new();
    let messages = |fixture: &Fixture| -> Vec<(u32, Option<String>)> {
        let runs = fixture.details().agent_runs.into_iter();
        runs.map(|run| (run.run, run.last_message.map(|message| message.text)))
            .collect()
    };
    let said = |text: &str| Some(text.to_owned());
    fixture.change(Trigger::PreparationSucceeded);
    fixture.agent_says(1, "working\n");
    assert_eq!(messages(&fixture), [(1, None)], "it is not its last yet");

    // The daemon was killed, so nothing says how the agent ended.
    fixture.change(Trigger::DaemonCrashed);
    assert_eq!(messages(&fixture), [(1, said("working"))]);

    fixture.change(Trigger::Recheck);
    fixture.change(Trigger::CheckFailed);
    fixture.retry(Trigger::Retry, TaskState::Preparing, false);
    fixture.change(Trigger::PreparationSucceeded);
    fixture.agent_says(3, "second\n");
    let note = AgentNote {
        text: "look".to_owned(),
        is_cut: false,
        is_complete: true,
        before_sent_back: false,
    };
    { fixture.store.record_note(fixture.task.id, note.clone()) }.unwrap();
    fixture.change(Trigger::AgentSucceeded);
    assert_eq!(
        messages(&fixture),
        [(1, said("working")), (3, said("second"))]
    );

    // The log of a conversation holds what its terminal showed.
    fixture.change(Trigger::CheckFailed);
    fixture.retry(Trigger::Talk, TaskState::Running, true);
    fixture.agent_says(4, "a screen\n");
    fixture.change(Trigger::AgentSucceeded);
    assert_eq!(
        messages(&fixture),
        [(1, said("working")), (3, said("second")), (4, None)]
    );
    let details = fixture.details();
    assert!(details.interactive);
    let notes: Vec<_> = details.agent_runs.into_iter().map(|run| run.note).collect();
    assert_eq!(notes, [None, Some(note), None]);

    // An issue belongs to the run whose note it is from, also after a later run.
    let issue = NoteIssue {
        number: 61,
        url: "https://github.com/yournook/app/issues/61".to_owned(),
    };
    let opened = IssueOpened {
        run: 3,
        issue: issue.clone(),
    };
    { fixture.store.record_issue(fixture.task.id, opened) }.unwrap();
    let runs = fixture.details().agent_runs.into_iter();
    let issues: Vec<_> = runs.map(|run| run.issue).collect();
    assert_eq!(issues, [None, Some(issue), None]);

    fs::remove_dir_all(&fixture.logs).unwrap();
    assert_eq!(messages(&fixture), [(1, None), (3, None), (4, None)]);
}

#[test]
fn a_run_has_its_operations_if_their_file_is_there_and_the_log_tells_if_it_is_unreadable() {
    let fixture = Fixture::new();
    let operations = || logged(|| fixture.details().agent_runs.remove(0).operations.log);
    let file = operation::log::path(&task_log::run_dir(&fixture.logs, 1));
    // An agent without a hook has no such file, and nothing is wrong with that.
    assert_eq!(operations(), (None, String::new()));

    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let line = r#"{"type":"operation","run":1,"number":2,"at_ms":7,"call":null,"operation":{"kind":"command","command":"ls"},"answer":"allow"}"#;
    let cut = r#"{"type":"cut","message":"more was left out"}"#;
    fs::write(&file, format!("{line}\n{line}\n{cut}\n")).unwrap();
    let log = OperationsLog {
        total: 2,
        is_cut: true,
        file: file.clone(),
    };
    assert_eq!(operations(), (Some(log), String::new()));

    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let (log, text) = operations();
    assert_eq!(log, None);
    assert!(text.contains("could not read the operations"), "{text}");
}

#[test]
fn the_checks_logs_risk_and_signals_of_several_runs_are_told_apart() {
    use CheckOutcome::Passed;

    let mut fixture = Fixture::new();
    fixture.change(Trigger::PreparationSucceeded);
    fixture.change(Trigger::AgentSucceeded);
    fixture.check(1, 1, "fmt", Some(Passed));
    fixture.check(1, 2, "test", Some(Passed));
    let risk = Risk {
        level: RiskLevel::Medium,
        rules: Vec::new(),
    };
    fixture
        .store
        .record_risk(fixture.task.id, risk.clone())
        .unwrap();
    fixture.signal("first");
    fixture.change(Trigger::SignalsFound);
    let details = fixture.details();
    assert_eq!(details.runs, 1);
    assert_eq!(details.signals.len(), 1);
    assert_eq!(details.risk, Some(risk));

    // The second run is cut short while its second check runs.
    fixture.change(Trigger::Recheck);
    fixture.check(2, 1, "fmt", Some(Passed));
    fixture.check(2, 2, "test", None);
    let details = fixture.details();
    assert_eq!(details.runs, 2);
    assert_eq!(details.signals, []);
    assert_eq!(details.risk, None);
    assert_eq!(
        logs(&details),
        [
            ("check-1", 1, "fmt", true),
            ("check-2", 1, "test", true),
            ("run-2/check-1", 2, "fmt", true),
            ("run-2/check-2", 2, "test", false),
        ]
    );

    fixture.change(Trigger::Interrupted);
    fixture.change(Trigger::Recheck);
    fixture.check(3, 1, "fmt", Some(Passed));
    fixture.check(3, 2, "test", Some(Passed));
    fixture.signal("third");
    fixture.change(Trigger::SignalsFound);
    let details = fixture.details();

    assert_eq!(details.runs, 3);
    let steps: Vec<(&str, u32)> = details
        .checks
        .iter()
        .map(|check| (&*check.step, check.run))
        .collect();
    assert_eq!(
        steps,
        [
            ("check-1", 1),
            ("check-2", 1),
            ("run-2/check-1", 2),
            ("run-3/check-1", 3),
            ("run-3/check-2", 3),
        ]
    );
    let details_signals: Vec<&str> = details.signals.iter().map(|s| &*s.detail).collect();
    assert_eq!(details_signals, ["third"]);
    // The check that was cut short keeps its name, and its log has ended.
    assert_eq!(
        logs(&details),
        [
            ("check-1", 1, "fmt", true),
            ("check-2", 1, "test", true),
            ("run-2/check-1", 2, "fmt", true),
            ("run-2/check-2", 2, "test", true),
            ("run-3/check-1", 3, "fmt", true),
            ("run-3/check-2", 3, "test", true),
        ]
    );
    assert_eq!(details.task.state, TaskState::NeedsReview);
    // The runs of this fixture record no settings, and so no names of checks.
    assert_eq!(details.unfinished_checks, []);
}

#[test]
fn after_a_conversation_in_which_nothing_happened_all_is_as_it_was_before() {
    let mut fixture = verifying(&[("test", Fail)]);
    let committed = CommitRecorded {
        commit: "c0ffee".to_owned(),
        created: true,
    };
    { fixture.store.record_commit(fixture.task.id, committed) }.unwrap();
    let summary = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: Vec::new(),
    };
    { fixture.store.record_diff_summary(fixture.task.id, summary) }.unwrap();
    fixture.check(1, 1, "test", Some(CheckOutcome::Passed));
    let risk = Risk {
        level: RiskLevel::Medium,
        rules: Vec::new(),
    };
    fixture.store.record_risk(fixture.task.id, risk).unwrap();
    fixture.signal("first");
    fixture.change(Trigger::SignalsFound);
    fixture.decide(Verdict::Rejected {
        reason: "Use a table".to_owned(),
    });
    let before = fixture.details();
    assert_eq!((before.back_in_run, before.checked_run()), (None, 1));

    for runs in [2, 3] {
        fixture.retry(Trigger::Talk, TaskState::Running, true);
        let talking = fixture.details();
        assert_eq!((talking.back_in_run, talking.decision), (None, None));
        fixture.go_back();

        let after = fixture.details();
        assert_eq!((after.runs, after.back_in_run), (runs, Some(1)));
        assert_eq!(after.checked_run(), 1);
        let expected = TaskDetails {
            interactive: true,
            agent: Some("plain".to_owned()),
            agent_runs: after.agent_runs.clone(),
            runs,
            back_in_run: Some(1),
            settled_in_run: Some(1),
            ..before.clone()
        };
        assert_eq!(after, expected);
    }

    fixture.change(Trigger::Recheck);
    let again = fixture.details();
    assert_eq!((again.back_in_run, again.checked_run()), (None, 4));
}

#[test]
fn the_gates_of_an_earlier_run_do_not_speak_for_a_run_without_one() {
    // The person approved what the retry did, which no gate has seen.
    let mut fixture = verifying(&[("test", Fail)]);
    fixture.check(1, 1, "test", Some(CheckOutcome::Failed));
    fixture.change(Trigger::CheckFailed);
    fixture.retry(Trigger::Retry, TaskState::Preparing, false);
    fixture.change(Trigger::PreparationSucceeded);
    fixture.change(Trigger::AgentSucceeded);
    fixture.change(Trigger::SignalsFound);
    fixture.decide(Verdict::Approved { reason: None });

    let details = fixture.details();
    assert_eq!((details.runs, details.checked_run()), (2, 2));
    assert_eq!(details.stops, 1);

    // A fix that changed nothing leaves the task as that run did.
    fixture.retry(Trigger::Fix, TaskState::Preparing, false);
    fixture.change(Trigger::PreparationSucceeded);
    fixture.change(Trigger::NothingChanged);
    let details = fixture.details();
    assert_eq!((details.runs, details.checked_run()), (3, 2));
}

#[test]
fn a_task_goes_back_to_the_last_run_that_its_state_is_from() {
    // A run without a change leaves the task as it was after the first one.
    let mut fixture = verifying(&[("test", Fail)]);
    fixture.change(Trigger::ChecksPassed);
    fixture.retry(Trigger::Talk, TaskState::Running, true);
    fixture.change(Trigger::NothingChanged);
    fixture.retry(Trigger::Talk, TaskState::Running, true);
    fixture.go_back();
    assert_eq!(fixture.details().back_in_run, Some(1));

    // One that had checks does not, and neither does one that ended in an error.
    let mut fixture = verifying(&[("test", Fail)]);
    fixture.change(Trigger::CheckFailed);
    fixture.change(Trigger::Recheck);
    fixture.change(Trigger::CheckFailed);
    fixture.retry(Trigger::Talk, TaskState::Running, true);
    fixture.go_back();
    assert_eq!(fixture.details().back_in_run, Some(2));
    fixture.retry(Trigger::Talk, TaskState::Running, true);
    fixture.change(Trigger::Interrupted);
    fixture.retry(Trigger::Talk, TaskState::Running, true);
    fixture.go_back();
    assert_eq!(fixture.task.state, TaskState::Error);
    assert_eq!(fixture.details().back_in_run, Some(4));

    // Neither does one whose conversation was gone, which is why the task is as it is.
    let mut fixture = verifying(&[("test", Fail)]);
    fixture.change(Trigger::SignalsFound);
    fixture.retry(Trigger::Resume, TaskState::Preparing, false);
    fixture.change(Trigger::ConversationGone);
    fixture.retry(Trigger::Talk, TaskState::Running, true);
    fixture.go_back();
    assert_eq!(fixture.details().back_in_run, Some(2));

    // A decision is about what an earlier run did.
    let mut fixture = verifying(&[("test", Fail)]);
    fixture.change(Trigger::SignalsFound);
    fixture.retry(Trigger::Talk, TaskState::Running, true);
    fixture.go_back();
    fixture.decide(Verdict::Rejected {
        reason: "Use a table".to_owned(),
    });
    fixture.retry(Trigger::Talk, TaskState::Running, true);
    fixture.go_back();
    assert_eq!(fixture.details().back_in_run, Some(1));
}

#[test]
fn only_a_task_in_which_something_runs_has_an_activity() {
    let printed = UNIX_EPOCH + Duration::from_secs(100);
    let activity = |waits_for_user| Activity {
        last_output: Some(printed),
        last_operation: None,
        waits_for_user,
    };
    let mut fixture = Fixture::new();
    let told = |fixture: &Fixture, now| {
        let mut task = fixture.store.task(fixture.task.id).unwrap();
        task.tell(now);
        task
    };
    let preparing = told(&fixture, Some(activity(true)));
    assert_eq!(preparing.activity, None);
    fixture.change(Trigger::PreparationSucceeded);
    let running = told(&fixture, Some(activity(true)));
    assert!(running.waits_for_user());
    let after = |seconds| activity(true).quiet_for(printed + Duration::from_secs(seconds));
    assert_eq!(
        (after(59), after(60)),
        (None, Some(Duration::from_secs(60)))
    );
    assert!(!told(&fixture, Some(activity(false))).waits_for_user());
    assert!(!told(&fixture, None).waits_for_user());

    fixture.change(Trigger::AgentSucceeded);
    assert_eq!(told(&fixture, Some(activity(false))).activity, None);
    fixture.starts(1, "test");
    let checking = told(&fixture, Some(activity(false)));
    assert_eq!(checking.activity, Some(activity(false)));
}

/// A Verifying task that is to run the `gates`.
fn verifying(gates: &[(&str, OnFail)]) -> Fixture {
    let mut fixture = Fixture::new();
    fixture.change(Trigger::PreparationSucceeded);
    fixture.change(Trigger::AgentSucceeded);
    fixture.plan(gates);
    fixture
}

/// The step, name, and state of each check without a result.
fn unfinished(fixture: &Fixture) -> Vec<(String, String, UnfinishedState)> {
    let checks = fixture.details().unfinished_checks.into_iter();
    checks
        .map(|check| (check.step, check.name, check.state))
        .collect()
}

fn is(step: &str, name: &str, state: UnfinishedState) -> (String, String, UnfinishedState) {
    (step.to_owned(), name.to_owned(), state)
}

#[test]
fn the_checks_of_a_run_are_known_before_they_run() {
    let mut fixture = verifying(&[("fmt", Fail), ("test", Fail), ("mutants", Review)]);
    let to_come = [
        is("check-1", "fmt", ToCome),
        is("check-2", "test", ToCome),
        is("check-3", "mutants", ToCome),
    ];
    assert_eq!(unfinished(&fixture), to_come);

    fixture.check(1, 1, "fmt", Some(CheckOutcome::Passed));
    assert_eq!(unfinished(&fixture), to_come[1..]);
    fixture.check(1, 2, "test", None);
    let runs = is("check-2", "test", Running);
    assert_eq!(unfinished(&fixture), [runs, to_come[2].clone()]);
}

#[test]
fn a_check_runs_as_soon_as_its_event_or_its_log_is_there() {
    let mut fixture = verifying(&[("fmt", Fail), ("test", Fail)]);
    let expected = [is("check-1", "fmt", Running), is("check-2", "test", ToCome)];
    fixture.write_logs(1, 1);
    assert_eq!(unfinished(&fixture), expected);

    fs::remove_dir_all(&fixture.logs).unwrap();
    fixture.starts(1, "fmt");
    assert_eq!(unfinished(&fixture), expected);
}

#[test]
fn after_a_check_that_failed_the_task_only_the_gates_for_review_do_not_run() {
    for outcome in [CheckOutcome::Failed, CheckOutcome::TimedOut] {
        let gates = [("fmt", Fail), ("test", Fail), ("mutants", Review)];
        let mut fixture = verifying(&gates);
        fixture.check(1, 1, "fmt", Some(outcome));
        let mutants = is("check-3", "mutants", DidNotRun);
        let test = is("check-2", "test", ToCome);
        assert_eq!(unfinished(&fixture), [test, mutants.clone()]);

        fixture.check(1, 2, "test", Some(CheckOutcome::Passed));
        fixture.change(Trigger::CheckFailed);
        assert_eq!(unfinished(&fixture), [mutants]);
    }
}

#[test]
fn after_a_gate_for_review_that_did_not_pass_the_others_are_still_to_come() {
    let mut fixture = verifying(&[("mutants", Review), ("coverage", Review)]);
    fixture.starts(1, "mutants");
    fixture.ends("mutants", Review, CheckOutcome::Failed);
    let coverage = is("check-2", "coverage", ToCome);
    assert_eq!(unfinished(&fixture), [coverage]);
}

#[test]
fn a_check_that_waits_for_another_task_is_not_still_to_come() {
    let mut fixture = verifying(&[("mutants", Review), ("coverage", Review)]);
    let waiting = CheckWaiting {
        name: "mutants".to_owned(),
        number: 1,
        total: 2,
        waits_for: WaitsFor::Task(OtherTask {
            project: None,
            task: TaskId::new(19),
        }),
    };
    { fixture.store.record_check_waiting(fixture.task.id, waiting) }.unwrap();
    let coverage = is("check-2", "coverage", ToCome);
    let mutants = is("check-1", "mutants", Waiting);
    assert_eq!(unfinished(&fixture), [mutants, coverage.clone()]);

    fixture.check(1, 1, "mutants", None);
    let mutants = is("check-1", "mutants", Running);
    assert_eq!(unfinished(&fixture), [mutants, coverage]);
}

#[test]
fn the_checks_of_a_run_that_was_cut_short_stopped_or_did_not_run() {
    let mut fixture = verifying(&[("fmt", Fail), ("test", Fail)]);
    fixture.check(1, 1, "fmt", None);
    fixture.change(Trigger::Interrupted);
    let first = [
        is("check-1", "fmt", Stopped),
        is("check-2", "test", DidNotRun),
    ];
    assert_eq!(unfinished(&fixture), first);

    // Another run has other checks, and those of the first one stay as they are.
    fixture.change(Trigger::Recheck);
    assert_eq!(unfinished(&fixture), first);
    fixture.plan(&[("lint", Fail)]);
    let second = is("run-2/check-1", "lint", ToCome);
    assert_eq!(unfinished(&fixture), [&first[..], &[second]].concat());
    let runs = fixture.details().unfinished_checks.into_iter();
    assert_eq!(runs.map(|check| check.run).collect::<Vec<_>>(), [1, 1, 2]);
}
