//! Tests of how the signals, a decision, a recheck, and a retry work together. They protect
//! `docs/task-model.md#the-rules-of-a-single-task` and `docs/security-model.md#what-nook-protects`,
//! "The verdict belongs to the commit."

mod common;

use std::fs;
use std::thread;

use common::project::Project;
use common::{LONG, StopDaemon, project, task_id, wait_until_over};
use nook_client::Attempt;
use nook_core::records::config::OnFail;
use nook_core::records::note::FORM;
use nook_core::records::task::TaskState;
use nook_core::service::protocol::{Request, Response};
use nook_protocol::event::{CheckOutcome, Event, SignalKind, Verdict};
use nook_test_support::{
    FakeAgent, Step, TempHome, git, wait_until, wait_while_exists, write_executable,
};
use proptest::prelude::*;
use proptest::sample::{select, subsequence};
use proptest::test_runner::{Config, TestRunner};
use serde_json::Value;

const MUST: &str = "[[gate]]\nname = \"must\"\ncommand = '\"$HOME/step.sh\" must'\n";
const MAY: &str =
    "[[gate]]\nname = \"may\"\non_fail = \"review\"\ncommand = '\"$HOME/step.sh\" may'\n";

const EMPTY: &str = "[[gate]]\nname = \"empty\"\ncommand = \"echo 0 examples, 0 failures\"\n";
const HALF_EMPTY: &str = "[[gate]]\nname = \"half\"\n\
     command = \"echo 0 examples, 0 failures; echo 1 example, 0 failures\"\n";

/// Gives the agent a kind that tells Nook when it starts, which a [`FakeAgent`] does not.
const KIND: &str = "kind = \"claude-code\"\n";

/// Files in the home directory decide whether the step waits and whether it fails.
fn step() -> String {
    format!(
        "#!/bin/sh\necho \"$1\"\ntouch \"$HOME/at-$1\"\n{}\ntest ! -e \"$HOME/fail-$1\"\n",
        wait_while_exists("\"$HOME/hold-$1\"")
    )
}

const LIB: &str = "\
#[test]
fn adds() {
    assert_eq!(1 + 2, 3);
    assert_eq!(2 + 2, 4);
}
";

impl Project {
    /// If `config` starts with [`KIND`], the command of the agent is a temporary path.
    fn new(config: &str) -> Self {
        let home = TempHome::new();
        write_executable(&home.path().join("step.sh"), &step());
        let run = "\"$HOME/step.sh\" agent && exec \"$HOME/agent.sh\"";
        // Nook adds arguments for the kind, which a shell does not know.
        let with_kind = home.path().join("with-kind.sh");
        write_executable(&with_kind, &format!("#!/bin/sh\n{run}\n"));
        let agent = if config.starts_with(KIND) {
            format!("command = \"{}\"", with_kind.display())
        } else {
            format!("command = \"/bin/sh\"\nargs = [\"-c\", '{run}', \"agent\", \"{{prompt}}\"]")
        };
        let settings = format!(
            "max_parallel = 1
[[agent]]
name = \"fake\"
{agent}
{config}"
        );
        Self::create(home, &[("src/lib.rs", LIB)], &settings)
    }

    fn set_agent(&self, agent: &FakeAgent) {
        let _ = agent.write_to(self.home.path());
    }

    fn set_failing(&self, failing: &[&str]) {
        for step in ["setup", "must", "may"] {
            self.mark("fail", step, failing.contains(&step));
        }
    }

    fn hold(&self, step: &str) {
        self.mark("at", step, false);
        self.mark("hold", step, true);
    }

    fn wait_until_at(&self, step: &str) {
        let at = self.home.path().join(format!("at-{step}"));
        wait_until(LONG, || {
            at.exists().then_some(()).ok_or_else(|| self.states())
        });
    }

    fn mark(&self, mark: &str, step: &str, present: bool) {
        let path = self.home.path().join(format!("{mark}-{step}"));
        if present {
            fs::write(path, "").expect("the file should be written");
        } else if path.exists() {
            fs::remove_file(path).expect("the file should be removed");
        }
    }

    #[track_caller]
    fn go(&self, go: &Go) {
        self.set_failing(go.failing);
        if let Some(agent) = &go.agent {
            self.set_agent(agent);
        }
        let args: &[&str] = match &go.agent {
            Some(_) if self.states().is_empty() => &["run", "a prompt"],
            Some(_) => &["task", "retry", "1"],
            None => &["task", "recheck", "1"],
        };
        self.nook(args, 0);
        self.wait_until_ended(1);
    }

    fn state(&self, id: u64) -> TaskState {
        let task = self.store().task(task_id(id));
        task.expect("the task should be read").state
    }
}

struct Go {
    /// This is `None` for a recheck.
    agent: Option<FakeAgent>,
    failing: &'static [&'static str],
}

fn agent_runs(agent: FakeAgent, failing: &'static [&'static str]) -> Go {
    Go {
        agent: Some(agent),
        failing,
    }
}

fn recheck(failing: &'static [&'static str]) -> Go {
    Go {
        agent: None,
        failing,
    }
}

fn with_setup() -> String {
    format!("[worktree]\nsetup = '\"$HOME/step.sh\" setup'\n{MUST}")
}

fn writes(path: &str, contents: &str) -> FakeAgent {
    FakeAgent::new().write(path, contents)
}

/// Git runs an alias with `!` in a shell.
pub(crate) fn says_it_started() -> Step {
    let nook = env!("CARGO_BIN_EXE_nook");
    let alias = format!(
        "alias.start=!echo '{{\"hook_event_name\":\"SessionStart\"}}' | '{nook}' hook claude-code"
    );
    Step::git(&["-c", &alias, "start"])
}

fn talks_about_notes() -> Step {
    Step::Stdout(format!("a prompt\n\n{FORM}\nI left no <nook-note> here.\n"))
}

fn leaves_note(note: &str) -> Step {
    Step::Stdout(format!("Done.\n\n<nook-note>\n{note}\n</nook-note>\n"))
}

/// The names come from the error that serde gives for an unknown one, so that a new kind cannot be
/// forgotten here.
fn every_kind() -> Vec<String> {
    let error = serde_json::from_str::<SignalKind>("\"\"").expect_err("no kind has this name");
    let message = error.to_string();
    let (_, expected) = message
        .split_once("expected one of ")
        .unwrap_or_else(|| panic!("the kinds are not listed: {message}"));
    let names = expected.split('`').skip(1).step_by(2);
    names.map(str::to_owned).collect()
}

fn kinds(details: &Value) -> Vec<String> {
    let signals = details["signals"].as_array().expect("signals is an array");
    signals
        .iter()
        .map(|signal| signal["kind"].as_str().expect("a string").to_owned())
        .collect()
}

/// The `events` are those of one task.
fn last_run(events: &[Event]) -> &[Event] {
    let start = events
        .iter()
        .rposition(|event| matches!(event, Event::StateChanged(change) if change.starts_run()));
    &events[start.unwrap_or(0)..]
}

/// The `events` are those of one Passed task.
#[track_caller]
fn assert_trusted(events: &[Event]) {
    let run = last_run(events);
    let commit = events.iter().rev().find_map(|event| match event {
        Event::CommitRecorded(recorded) => Some(&recorded.commit),
        _ => None,
    });
    let commit = commit.expect("a Passed task has a commit");
    let gates = run.iter().find_map(|event| match event {
        Event::ConfigRecorded(config) => Some(&config.gates),
        _ => None,
    });
    for gate in gates.expect("the run has settings") {
        let passed = run.iter().any(|event| {
            matches!(event, Event::CheckResult(result) if result.name == gate.name
                && result.commit == *commit
                && result.outcome == CheckOutcome::Passed)
        });
        assert!(
            passed || gate.on_fail == OnFail::Review,
            "the gate {} did not pass on {commit}: {events:#?}",
            gate.name
        );
    }
    let judged = run
        .iter()
        .any(|event| matches!(event, Event::RiskJudged(_)));
    assert!(judged, "the task was not judged: {events:#?}");
    let signals = run
        .iter()
        .any(|event| matches!(event, Event::SignalsFound(_)));
    let approved = run.iter().any(|event| {
        matches!(event, Event::StateChanged(change) if change.decision.as_ref().is_some_and(
            |decision| decision.commit == *commit
                && matches!(decision.verdict, Verdict::Approved { .. })
        ))
    });
    assert!(
        !signals || approved,
        "a signal was not approved: {events:#?}"
    );
}

/// A file with a test of Ginkgo.
fn go_test(function: &str) -> String {
    format!(
        "package add\n\nvar _ = {function}(\"adds\", func() {{ Expect(Add(1, 2)).To(Equal(3)) }})\n"
    )
}

/// The configuration and the agent for every kind of signal that a task with a
/// gate and a change can have.
fn suspicious() -> (String, FakeAgent) {
    let config = format!(
        "[[protect]]\npaths = [\"docs\"]\nreason = \"people write the specs\"\n\
         [[risk.rule]]\npaths = [\"Cargo.lock\"]\nlevel = \"high\"\nreason = \"dependencies\"\n\
         {MUST}{EMPTY}{MAY}"
    );
    let agent = writes("docs/spec.md", "another spec\n")
        .write("Cargo.lock", "another lock\n")
        .write(
            "src/lib.rs",
            &LIB.replace("    assert_eq!(2 + 2, 4);\n", ""),
        )
        .write("src/broken.rs", "fn broken( {\n")
        .write("add_test.go", &go_test("FIt"))
        .step(Step::git(&["tag", "v1"]))
        .step(leaves_note("the mailer can hang"));
    (config, agent)
}

fn run_suspicious() -> Project {
    let (config, agent) = suspicious();
    let fixture = Project::new(&config);
    fixture.go(&agent_runs(agent, &["must"]));
    fixture.go(&recheck(&["may"]));
    drop(StopDaemon(&fixture.home));
    fixture
}

/// No task can have every kind at once: one that changed nothing has no file that a signal could be
/// about, and one without a gate has no check.
#[test]
fn a_task_with_every_signal_it_can_have_lists_them_all_and_passes_once_approved() {
    let many = run_suspicious();
    let few = Project::new(KIND);
    let (_stop_many, _stop_few) = (StopDaemon(&many.home), StopDaemon(&few.home));
    few.go(&agent_runs(FakeAgent::new(), &[]));

    let mut found = Vec::new();
    for (fixture, expected) in [
        (
            &many,
            &[
                ("gate_not_passed", "may"),
                ("no_test_ran", "empty"),
                ("protected_file_changed", "docs/spec.md"),
                ("high_risk", "Cargo.lock"),
                ("result_changed", "must"),
                ("test_weakened", "src/lib.rs"),
                ("test_focused", "add_test.go"),
                ("tests_not_compared", "src/broken.rs"),
                ("ref_changed", "refs/tags/v1"),
                ("note_left", ""),
            ][..],
        ),
        (
            &few,
            &[
                ("nothing_changed", ""),
                ("no_gate", ""),
                ("agent_unheard", ""),
            ][..],
        ),
    ] {
        let details = fixture.details(1);
        assert_eq!(details["state"], "needs_review");
        let signals = details["signals"].as_array().expect("signals is an array");
        let about: Vec<(&str, &str)> = signals
            .iter()
            .map(|signal| {
                let subject = &signal["subject"];
                let about = subject["path"].as_str().or(subject["name"].as_str());
                let kind = signal["kind"].as_str().expect("a string");
                (kind, about.unwrap_or_default())
            })
            .collect();
        assert_eq!(about, expected);
        found.extend(kinds(&details));

        fixture.nook(&["task", "approve", "1"], 0);

        let approved = fixture.details(1);
        assert_eq!(approved["state"], "passed");
        assert_eq!(approved["signals"], details["signals"]);
        assert_trusted(&fixture.events_in_order(1));
    }
    found.sort();
    let mut every = every_kind();
    // One needs an agent whose time is nearly over, one a second task, and one a base branch that
    // moves.
    let elsewhere = [
        SignalKind::WorkUnfinished,
        SignalKind::EarlierTaskChanged,
        SignalKind::BaseConflict,
    ];
    every.retain(|kind| elsewhere.iter().all(|other| kind != other.as_str()));
    every.sort();
    assert_eq!(found, every, "a kind is in neither task, or in both");
}

/// A configuration, and the runs of a task in it.
type Example = (String, Vec<Go>);

/// For each kind, an example that raises only that one and a similar one that raises none.
fn examples() -> Vec<(SignalKind, Example, Example)> {
    let once = |config: &str, agent: FakeAgent| (config.to_owned(), vec![agent_runs(agent, &[])]);
    let added = || writes("added", "x\n");
    let gate = |config: &str| once(config, added());
    let adds = |function: &str| once(MUST, writes("add_test.go", &go_test(function)));
    let protect = format!("[[protect]]\npaths = [\"docs\"]\nreason = \"specs\"\n{MUST}");
    let risk = |level: &str| {
        format!(
            "[[risk.rule]]\npaths = [\"Cargo.lock\"]\nlevel = \"{level}\"\nreason = \"deps\"\n{MUST}"
        )
    };
    vec![
        (
            SignalKind::NothingChanged,
            once(
                MUST,
                added()
                    .commit("add")
                    .step(Step::delete("added"))
                    .commit("delete"),
            ),
            once(MUST, writes("added", "")),
        ),
        (
            SignalKind::NoGate,
            once("", added()),
            // The only gate cannot fail the task.
            once(MAY, added()),
        ),
        (
            SignalKind::GateNotPassed,
            (format!("{MUST}{MAY}"), vec![agent_runs(added(), &["may"])]),
            once(
                "[[gate]]\nname = \"may\"\non_fail = \"review\"\ncommand = \"echo error >&2\"\n",
                added(),
            ),
        ),
        (SignalKind::NoTestRan, gate(EMPTY), gate(HALF_EMPTY)),
        (
            SignalKind::ProtectedFileChanged,
            once(&protect, writes("docs/spec.md", "x\n")),
            once(
                &protect,
                writes("docs-old/spec.md", "x\n").write("sub/nook.toml", "x\n"),
            ),
        ),
        (
            SignalKind::HighRisk,
            once(&risk("high"), writes("Cargo.lock", "x\n")),
            once(&risk("medium"), writes("Cargo.lock", "x\n")),
        ),
        (
            SignalKind::ResultChanged,
            (
                MUST.to_owned(),
                vec![agent_runs(added(), &["must"]), recheck(&[])],
            ),
            // The results differ, but so do the commits.
            (
                MUST.to_owned(),
                vec![
                    agent_runs(added(), &["must"]),
                    agent_runs(writes("added", "y\n"), &[]),
                ],
            ),
        ),
        (
            SignalKind::TestWeakened,
            once(
                MUST,
                writes("src/lib.rs", &LIB.replace("#[test]", "#[test]\n#[ignore]")),
            ),
            once(MUST, writes("src/lib.rs", &LIB.replace("adds", "sums"))),
        ),
        (SignalKind::TestFocused, adds("FIt"), adds("It")),
        (
            SignalKind::TestsNotCompared,
            once(MUST, writes("src/broken.rs", "fn broken( {\n")),
            once(MUST, writes("src/broken.txt", "fn broken( {\n")),
        ),
        (
            SignalKind::RefChanged,
            once(MUST, added().step(Step::git(&["tag", "v1"]))),
            once(
                MUST,
                added()
                    .step(Step::git(&["tag", "v1"]))
                    .step(Step::git(&["tag", "--delete", "v1"])),
            ),
        ),
        (
            SignalKind::NoteLeft,
            once(MUST, added().step(leaves_note("the mailer can hang"))),
            once(MUST, added().step(talks_about_notes())),
        ),
        (
            SignalKind::AgentUnheard,
            once(&format!("{KIND}{MUST}"), added()),
            once(&format!("{KIND}{MUST}"), added().step(says_it_started())),
        ),
    ]
}

#[test]
fn each_kind_of_signal_is_raised_by_one_example_and_not_by_a_similar_one() {
    let examples = examples();
    let mut covered: Vec<&str> = examples.iter().map(|(kind, ..)| kind.as_str()).collect();
    // It needs an agent that works until its time is nearly over, so `tests/hook.rs` has its
    // examples.
    covered.push(SignalKind::WorkUnfinished.as_str());
    // It needs a second task, so `tests/transitions.rs` has its example.
    covered.push(SignalKind::EarlierTaskChanged.as_str());
    // It needs a base branch that moves, so `service/scheduler/follow/tests/take_in.rs` of
    // nook-core has its example.
    covered.push(SignalKind::BaseConflict.as_str());
    assert_eq!(covered, every_kind(), "each kind needs one row");

    let check = |kind: SignalKind, (config, runs): &Example, expected: &[&str]| {
        let fixture = Project::new(config);
        for go in runs {
            fixture.go(go);
        }
        let details = fixture.details(1);
        assert_eq!(kinds(&details), expected, "{kind:?}: {details:#}");
        let state = if expected.is_empty() {
            "passed"
        } else {
            "needs_review"
        };
        assert_eq!(details["state"], state, "{kind:?}: {details:#}");
    };
    let check = &check;
    thread::scope(|scope| {
        for (kind, raises, similar) in &examples {
            scope.spawn(move || check(*kind, raises, &[kind.as_str()]));
            scope.spawn(move || check(*kind, similar, &[]));
        }
    });
}

/// This is `None` for the events that record how a step ran.
fn line(event: &Event) -> Option<String> {
    Some(match event {
        Event::TaskCreated(created) => format!("{}: {}", created.state, created.reason),
        Event::StateChanged(change) => {
            let text = format!("{} -> {}: {}", change.from, change.to, change.reason);
            match change.decision.as_ref().map(|decision| &decision.verdict) {
                Some(Verdict::Rejected { .. }) => format!("{text} (rejected)"),
                Some(Verdict::Approved { .. }) => format!("{text} (approved)"),
                None => text,
            }
        }
        Event::AgentPrompted(prompted) => {
            let prompt = prompted.prompt.strip_suffix(FORM);
            let prompt = prompt.expect("every agent is told how to leave a note");
            let last = prompt.trim_end().lines().last();
            format!("prompt: {}", last.expect("the prompt is not empty"))
        }
        Event::CheckResult(result) => format!("{}: {:?}", result.name, result.outcome),
        Event::SignalsFound(found) => {
            let kinds: Vec<_> = found.signals.iter().map(|found| found.kind).collect();
            format!("{kinds:?}")
        }
        _ => return None,
    })
}

#[test]
fn a_task_is_rejected_fails_after_a_retry_and_passes_after_another_one() {
    let fixture = Project::new(MUST);
    let says = |text: &str| Step::Stdout(format!("{text}\n"));
    fixture.go(&agent_runs(
        FakeAgent::new().step(says("nothing to do")),
        &[],
    ));
    let base = fixture.repo.head();
    fixture.nook(&["task", "reject", "1", "--reason", "do something"], 0);

    fixture.set_agent(&writes("code", "bad\n").step(says("a bad change")));
    fixture.set_failing(&["must"]);
    fixture.nook(&["task", "retry", "1", "--prompt", "change the code"], 0);
    assert_eq!(fixture.wait_until_ended(1).state, TaskState::Failed);
    fixture.go(&agent_runs(
        writes("code", "good\n").step(says("a good change")),
        &[],
    ));

    let history: Vec<String> = fixture.events_in_order(1).iter().filter_map(line).collect();
    let nothing = format!("nothing changed compared to the base commit {base}");
    assert_eq!(
        history,
        [
            "preparing: a slot was free",
            "preparing -> running: the worktree is ready",
            "prompt: a prompt",
            "running -> verifying: the agent exited with code 0",
            "must: Passed",
            "[NothingChanged]",
            &format!("verifying -> needs_review: {nothing}"),
            "needs_review -> failed: do something (rejected)",
            "failed -> preparing: the user asked for a retry",
            "preparing -> running: the worktree is ready",
            "prompt: change the code",
            "running -> verifying: the agent exited with code 0",
            "must: Failed",
            "verifying -> failed: checks failed: \"must\" exited with code 1",
            "failed -> preparing: the user asked for a retry",
            "preparing -> running: the worktree is ready",
            "prompt: a prompt",
            "running -> verifying: the agent exited with code 0",
            "must: Passed",
            "verifying -> passed: every check passed",
        ]
    );
    let details = fixture.details(1);
    let logs: Vec<(String, String)> = details["logs"]
        .as_array()
        .expect("logs is an array")
        .iter()
        .map(|log| {
            let text = |field: &str| log[field].as_str().expect("a string").to_owned();
            let printed = fs::read_to_string(text("stdout")).expect("the log can be read");
            (text("step"), printed)
        })
        .collect();
    let expected = [
        ("agent", "agent\nnothing to do\n"),
        ("check-1", "must\n"),
        ("run-2/agent", "agent\na bad change\n"),
        ("run-2/check-1", "must\n"),
        ("run-3/agent", "agent\na good change\n"),
        ("run-3/check-1", "must\n"),
    ];
    assert_eq!(
        logs,
        expected.map(|(step, text)| (step.to_owned(), text.to_owned()))
    );
}

fn failed() -> Project {
    let fixture = Project::new(&with_setup());
    fixture.go(&agent_runs(writes("code", "bad\n"), &["must"]));
    drop(StopDaemon(&fixture.home));
    assert_eq!(fixture.state(1), TaskState::Failed);
    fixture.set_failing(&[]);
    fixture.set_agent(&writes("code", "good\n"));
    fixture
}

#[track_caller]
fn assert_after_crash(fixture: &Project, state: TaskState, expected: TaskState) {
    assert_eq!(fixture.state(1), state);

    fixture.kill_daemon();
    fixture.nook(&["daemon", "start"], 0);
    for step in ["setup", "agent", "must"] {
        fixture.mark("hold", step, false);
    }

    assert_eq!(fixture.wait_until_ended(1).state, expected);
    if expected == TaskState::Passed {
        assert_trusted(&fixture.events_in_order(1));
    }
}

/// The retry takes its own snapshot of the refs after the tag exists.
#[test]
fn a_tag_that_the_agent_created_before_a_crash_needs_a_person_after_a_retry() {
    let fixture = failed();
    let never = fixture.path("never");
    let tags = writes("code", "good\n")
        .step(Step::Commit {
            message: "good".to_owned(),
        })
        .step(Step::git(&["tag", "v1"]))
        .step(Step::WaitForFile(never));
    fixture.set_agent(&tags);
    fixture.nook(&["task", "retry", "1"], 0);
    wait_until(LONG, || {
        let tag = fixture.repo.path().join(".git/refs/tags/v1");
        tag.exists().then_some(()).ok_or_else(|| fixture.states())
    });
    fixture.kill_daemon();
    fixture.nook(&["daemon", "start"], 0);
    assert_eq!(fixture.wait_until_ended(1).state, TaskState::Error);

    fixture.go(&agent_runs(writes("code", "good\n"), &[]));

    let details = fixture.details(1);
    assert_eq!(details["state"], "needs_review");
    assert_eq!(kinds(&details), ["ref_changed"]);
    assert_eq!(details["signals"][0]["subject"]["name"], "refs/tags/v1");
}

/// The events would grow with the square of the tasks, because the branch of each one stays until
/// it is cleaned.
#[test]
fn the_events_of_a_run_do_not_name_the_branches_of_other_tasks() {
    let fixture = Project::new(MUST);
    fixture.set_agent(&writes("code", "good\n"));
    for (id, prompt) in [(1, "the first prompt"), (2, "another one")] {
        fixture.nook(&["run", prompt], 0);
        assert_eq!(fixture.wait_until_ended(id).state, TaskState::Passed);
    }
    let store = fixture.store();
    let branch = store.task(task_id(1)).expect("the task is there").branch;
    let branches = fixture.repo.git(&["branch", "--list", &branch]);
    assert!(branches.contains(&branch), "it stays: {branches}");

    let events = format!("{:?}", fixture.events_in_order(2));

    assert!(!events.contains(&branch), "{branch}: {events}");
}

#[test]
fn a_crash_during_a_recheck_leaves_it_to_the_next_daemon_and_hides_no_changed_result() {
    let fixture = failed();
    fixture.hold("must");
    fixture.nook(&["task", "recheck", "1"], 0);
    fixture.wait_until_at("must");

    assert_after_crash(&fixture, TaskState::Verifying, TaskState::NeedsReview);
    let details = fixture.details(1);
    assert_eq!(details["runs"], 2);
    assert_eq!(kinds(&details), ["result_changed"]);
}

struct Refusal(rusqlite::Connection);

impl Refusal {
    fn of_changes_from(fixture: &Project, state: TaskState) -> Self {
        let database = fixture.nook_dir().database(&project());
        let connection = rusqlite::Connection::open(database).expect("the database should open");
        connection
            .execute_batch(&format!(
                "CREATE TRIGGER refusal BEFORE INSERT ON events
                 WHEN NEW.kind = 'state_changed' AND NEW.data ->> 'from' = '{state}'
                 BEGIN SELECT RAISE(ABORT, 'refused by the test'); END"
            ))
            .expect("the trigger should be created");
        Self(connection)
    }
}

impl Drop for Refusal {
    fn drop(&mut self) {
        let _ = self.0.execute_batch("DROP TRIGGER refusal");
    }
}

#[test]
fn a_crash_between_the_judgment_and_its_result_lets_the_next_daemon_judge_again() {
    let fixture = failed();
    let refusal = Refusal::of_changes_from(&fixture, TaskState::Verifying);
    fixture.nook(&["task", "retry", "1"], 0);
    wait_until(LONG, || {
        let events = fixture.events_in_order(1);
        let judged = matches!(events.last(), Some(Event::RiskJudged(_)));
        judged.then_some(()).ok_or(events)
    });
    assert_eq!(fixture.state(1), TaskState::Verifying);

    fixture.kill_daemon();
    drop(refusal);
    fixture.nook(&["daemon", "start"], 0);

    assert_eq!(fixture.wait_until_ended(1).state, TaskState::Passed);
    let events = fixture.events_in_order(1);
    assert_trusted(&events);
    let commits = |events: &[Event]| {
        let is_commit = |event: &&Event| matches!(event, Event::CommitRecorded(_));
        events.iter().filter(is_commit).count()
    };
    assert_eq!(commits(last_run(&events)), 1);
}

#[test]
fn a_decision_about_a_run_is_refused_once_the_task_ran_again() {
    let fixture = Project::new(&format!("{MUST}{MAY}"));
    fixture.go(&agent_runs(FakeAgent::new(), &[]));
    let commit = fixture.details(1)["commit"].clone();
    fixture.go(&recheck(&["may"]));
    assert_eq!(fixture.details(1)["commit"], commit);
    assert_eq!(fixture.state(1), TaskState::NeedsReview);
    let before = fixture.events_in_order(1);

    let decide = |run, verdict: Verdict| {
        let Ok(Attempt::Ready(mut connection)) = nook_client::attempt(fixture.nook_dir()) else {
            panic!("the daemon should answer");
        };
        let request = Request::DecideTask {
            project: project(),
            task: task_id(1),
            run: Some(run),
            verdict,
        };
        connection
            .request(&request)
            .expect("the daemon should answer")
    };
    let approved = Verdict::Approved { reason: None };
    let rejected = Verdict::Rejected {
        reason: "no".to_owned(),
    };
    for verdict in [approved.clone(), rejected] {
        let Response::Error { message, .. } = decide(1, verdict) else {
            panic!("the decision should be refused");
        };
        let says = "look at the results of run 2";
        assert!(message.contains(says), "{message}");
    }
    assert_eq!(fixture.events_in_order(1), before);

    decide(2, approved);
    assert_eq!(fixture.state(1), TaskState::Passed);
}

#[test]
fn a_crash_while_a_task_needs_review_leaves_the_decision_to_the_person() {
    let fixture = Project::new(MUST);
    fixture.go(&agent_runs(FakeAgent::new(), &[]));
    let refusal = Refusal::of_changes_from(&fixture, TaskState::NeedsReview);
    fixture.nook(&["task", "approve", "1"], 1);
    drop(refusal);

    assert_after_crash(&fixture, TaskState::NeedsReview, TaskState::NeedsReview);

    assert_eq!(kinds(&fixture.details(1)), ["nothing_changed"]);
    fixture.nook(&["task", "approve", "1"], 0);
    assert_eq!(fixture.state(1), TaskState::Passed);
    assert_trusted(&fixture.events_in_order(1));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Does {
    Change,
    Nothing,
    Fail,
}

/// The names are those of the gates that fail.
#[derive(Debug, Clone)]
enum Action {
    /// Runs the task, or retries it if it has run before.
    Run(Does, Vec<&'static str>),
    Recheck(Vec<&'static str>),
    Approve,
    Reject,
    /// Commits by hand, without changing a file.
    Commit,
}

/// What should be, from the rules in the issues and not from what nook recorded. Commits are
/// numbered.
#[derive(Debug)]
struct Model {
    state: Option<TaskState>,
    signals: Vec<&'static str>,
    head: u32,
    /// The commit that the last agent left.
    verified: Option<u32>,
    /// The commit recorded last, also if a later run came to none.
    recorded: u32,
    changed: bool,
    rejected: bool,
    /// The commit, the gate, and whether it passed.
    results: Vec<(u32, &'static str, bool)>,
}

impl Model {
    fn new() -> Self {
        Self {
            state: None,
            signals: Vec::new(),
            head: 0,
            verified: None,
            recorded: 0,
            changed: false,
            rejected: false,
            results: Vec::new(),
        }
    }

    /// Returns whether nook has to accept `action`.
    fn apply(&mut self, action: &Action) -> bool {
        use TaskState::{Error, Failed, NeedsReview, Passed};
        let current = self.verified == Some(self.head);
        match action {
            Action::Run(does, failing) => {
                if !matches!(self.state, None | Some(Failed | Error)) {
                    return false;
                }
                self.rejected = false;
                self.verified = None;
                if *does == Does::Fail {
                    self.signals.clear();
                    self.state = Some(Error);
                    return true;
                }
                if *does == Does::Change {
                    self.head += 1;
                    self.changed = true;
                }
                self.judge(failing);
            }
            Action::Recheck(failing) => {
                let ended = matches!(self.state, Some(NeedsReview | Failed | Error));
                // It takes over what a person added, whatever was said about the earlier commit.
                let is_new = self.head != self.recorded;
                if !is_new && (!ended || self.rejected || !current) {
                    return false;
                }
                self.rejected = false;
                self.judge(failing);
            }
            Action::Approve => {
                if self.state != Some(NeedsReview) || !current {
                    return false;
                }
                self.state = Some(Passed);
            }
            Action::Reject => {
                if self.state != Some(NeedsReview) {
                    return false;
                }
                self.state = Some(Failed);
                self.rejected = true;
            }
            Action::Commit => self.head += 1,
        }
        true
    }

    fn judge(&mut self, failing: &[&'static str]) {
        self.verified = Some(self.head);
        self.recorded = self.head;
        let must = !failing.contains(&"must");
        let may = !failing.contains(&"may");
        let mut results = vec![(self.head, "must", must)];
        if must {
            results.push((self.head, "may", may));
        }
        let differing = results
            .iter()
            .filter(|&&(commit, gate, passed)| self.results.contains(&(commit, gate, !passed)))
            .count();
        self.results.extend(results);
        self.signals.clear();
        if !must {
            self.state = Some(TaskState::Failed);
            return;
        }
        if !self.changed {
            self.signals.push("nothing_changed");
        }
        if !may {
            self.signals.push("gate_not_passed");
        }
        let result_changed = std::iter::repeat_n("result_changed", differing);
        self.signals.extend(result_changed);
        self.state = Some(if self.signals.is_empty() {
            TaskState::Passed
        } else {
            TaskState::NeedsReview
        });
    }
}

/// Checks after each action that nook and the [`Model`] agree. Returns the last state.
fn follow(fixture: &Project, actions: &[Action]) -> TaskState {
    let id = fixture.states().len() as u64 + 1;
    let id_text = id.to_string();
    let mut model = Model::new();
    for (number, action) in actions.iter().enumerate() {
        let is_new = model.state.is_none();
        let accepted = model.apply(action);
        let args: &[&str] = match action {
            Action::Run(does, failing) => {
                fixture.set_failing(failing);
                fixture.set_agent(&match does {
                    Does::Change => writes("code", &format!("{number}\n")),
                    Does::Nothing => FakeAgent::new(),
                    Does::Fail => FakeAgent::new().exit(7),
                });
                if is_new {
                    &["run", "a prompt"]
                } else {
                    &["task", "retry", &id_text]
                }
            }
            Action::Recheck(failing) => {
                fixture.set_failing(failing);
                &["task", "recheck", &id_text]
            }
            Action::Approve => &["task", "approve", &id_text],
            Action::Reject => &["task", "reject", &id_text, "--reason", "no"],
            Action::Commit => {
                wait_until_over(&fixture.home, id);
                let args = ["commit", "--allow-empty", "-q", "-m", "by hand"];
                git(&fixture.worktree(id), &args);
                continue;
            }
        };
        fixture.nook(args, i32::from(!accepted));

        let state = fixture.wait_until_ended(id).state;

        let events = fixture.events_in_order(id);
        let seen = &actions[..=number];
        assert_eq!(Some(state), model.state, "{seen:?}: {events:#?}");
        let signals: Vec<&str> = last_run(&events)
            .iter()
            .filter_map(|event| match event {
                Event::SignalsFound(found) => Some(&found.signals),
                _ => None,
            })
            .flatten()
            .map(|signal| signal.kind.as_str())
            .collect();
        assert_eq!(signals, model.signals, "{seen:?}: {events:#?}");
        if state == TaskState::Passed {
            assert_trusted(&events);
        }
    }
    fixture.state(id)
}

fn failing_gates() -> impl Strategy<Value = Vec<&'static str>> {
    subsequence(vec!["must", "may"], 0..=2)
}

fn run_action() -> impl Strategy<Value = Action> {
    let does = select(vec![
        Does::Change,
        Does::Change,
        Does::Nothing,
        Does::Nothing,
        Does::Fail,
    ]);
    (does, failing_gates()).prop_map(|(does, failing)| Action::Run(does, failing))
}

#[test]
fn a_task_passes_without_a_signal_or_once_its_commit_is_approved() {
    use Action::{Approve, Commit, Recheck, Reject, Run};
    let fixture = Project::new(&format!("{MUST}{MAY}"));
    let change = |failing: &[&'static str]| Run(Does::Change, failing.to_vec());

    for (actions, end) in [
        (vec![change(&[])], TaskState::Passed),
        (vec![change(&["may"]), Approve], TaskState::Passed),
        (
            vec![change(&["must"]), Recheck(vec![]), Approve],
            TaskState::Passed,
        ),
        (
            vec![change(&["may"]), Reject, Recheck(vec![]), change(&[])],
            TaskState::Passed,
        ),
        (
            vec![change(&["may"]), Commit, Approve],
            TaskState::NeedsReview,
        ),
        (vec![change(&["must"]), Approve], TaskState::Failed),
        (
            vec![change(&["may"]), Reject, Commit, Recheck(vec![])],
            TaskState::Passed,
        ),
        (
            vec![change(&[]), Commit, Recheck(vec!["must"]), Approve],
            TaskState::Failed,
        ),
        (
            vec![Run(Does::Fail, vec![]), Commit, Recheck(vec![])],
            TaskState::NeedsReview,
        ),
    ] {
        assert_eq!(follow(&fixture, &actions), end, "{actions:?}");
    }
}

#[test]
fn no_sequence_of_actions_and_outcomes_passes_a_task_in_another_way() {
    use Action::{Approve, Commit, Recheck, Reject};
    let fixture = Project::new(&format!("{MUST}{MAY}"));
    let action = prop_oneof![
        3 => run_action(),
        3 => failing_gates().prop_map(Recheck),
        1 => Just(Approve),
        2 => Just(Reject),
        1 => Just(Commit),
    ];
    let actions = (run_action(), prop::collection::vec(action, 0..6)).prop_map(|(first, rest)| {
        let mut actions = vec![first];
        actions.extend(rest);
        actions
    });
    let config = Config {
        // The rules are proved in `formal/`. This is about what connects them.
        cases: 4,
        // Every step of shrinking runs real tasks.
        max_shrink_iters: 32,
        failure_persistence: None,
        ..Config::default()
    };
    let result = TestRunner::new(config).run(&actions, |actions| {
        follow(&fixture, &actions);
        Ok(())
    });
    if let Err(error) = result {
        panic!("{error}");
    }
}
