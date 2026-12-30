//! Tests of how the signals, the decision of a person, a recheck, and a retry
//! work together, through the binary and the daemon. The tests of each signal
//! and of each command alone are in other files. They protect
//! `docs/task-model.md#the-rules-of-a-single-task` and
//! `docs/security-model.md#what-nook-protects`, "The verdict belongs to the commit."

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Output, Stdio};
use std::thread;

use common::{
    LONG, StopDaemon, is_about_the_branch, is_alive, pid_in_lock, project, task_id, wait_until_over,
};
use nook_client::Attempt;
use nook_core::records::config::OnFail;
use nook_core::records::note::FORM;
use nook_core::records::store::EventStore;
use nook_core::records::task::TaskState;
use nook_core::service::protocol::{Request, Response};
use nook_core::system::paths::NookDir;
use nook_protocol::event::{CheckOutcome, Event, SignalKind, Verdict};
use nook_test_support::{
    FakeAgent, Step, TempHome, TestRepo, git, wait_until, wait_while_exists, write_executable,
};
use proptest::prelude::*;
use proptest::sample::{select, subsequence};
use proptest::test_runner::{Config, TestRunner};
use rustix::process::{Signal, kill_process};
use serde_json::{Value, json};

/// A gate that fails the task.
const MUST: &str = "[[gate]]\nname = \"must\"\ncommand = '\"$HOME/step.sh\" must'\n";
/// A gate that sends the task to review.
const MAY: &str =
    "[[gate]]\nname = \"may\"\non_fail = \"review\"\ncommand = '\"$HOME/step.sh\" may'\n";

/// A gate that passes although it runs no test.
const EMPTY: &str = "[[gate]]\nname = \"empty\"\ncommand = \"echo 0 examples, 0 failures\"\n";
/// A gate in which one runner has no test and another one has.
const HALF_EMPTY: &str = "[[gate]]\nname = \"half\"\n\
     command = \"echo 0 examples, 0 failures; echo 1 example, 0 failures\"\n";

/// Gives the agent a kind that tells Nook when it starts, which a [`FakeAgent`] does not.
const KIND: &str = "kind = \"claude-code\"\n";

/// Runs at the start of every step, with the name of the step. The test decides
/// with files in the home directory whether the step waits and whether it fails.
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

/// The registered project `app` with one slot. Its `nook.toml` names no
/// temporary path, so the base commit is the same in every fixture with the same
/// configuration.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// `config` follows the agent in `nook.toml`. If it starts with [`KIND`], the agent has
    /// that, and its command is a temporary path.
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
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write("src/lib.rs", LIB);
        repo.write_nook_toml(&format!(
            "max_parallel = 1\n[[agent]]\nname = \"fake\"\n{agent}\n{config}"
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    /// Runs `nook` with `args`.
    fn output(&self, args: &[&str]) -> Output {
        self.home
            .command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(self.repo.path())
            .stdin(Stdio::null())
            .output()
            .expect("nook should run")
    }

    /// Runs `nook` with `args`, which must exit with `code`.
    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> Output {
        let output = self.output(args);
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        output
    }

    /// Makes `agent` the one that runs next.
    fn set_agent(&self, agent: &FakeAgent) {
        let _ = agent.write_to(self.home.path());
    }

    /// Makes the steps in `failing` fail from now on, and no other step.
    fn set_failing(&self, failing: &[&str]) {
        for step in ["setup", "must", "may"] {
            self.mark("fail", step, failing.contains(&step));
        }
    }

    /// Makes `step` wait from now on.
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

    /// Does `go` with task 1, which must be accepted, and waits until the task has
    /// ended.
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

    #[track_caller]
    fn wait_until_ended(&self, id: u64) -> TaskState {
        wait_until(LONG, || {
            let state = self.state(id);
            state.is_finished().then_some(state).ok_or(state)
        })
    }

    /// The `task` of `nook status <id> --json`.
    #[track_caller]
    fn details(&self, id: u64) -> Value {
        let output = self.nook(&["status", &id.to_string(), "--json"], 0);
        let mut json: Value = serde_json::from_slice(&output.stdout).expect("the output is JSON");
        json["task"].take()
    }

    fn store(&self) -> EventStore {
        EventStore::open(&self.nook_dir(), &project()).expect("the store should open")
    }

    fn nook_dir(&self) -> NookDir {
        NookDir::new(self.home.nook_dir())
    }

    fn states(&self) -> Vec<TaskState> {
        let tasks = self.store().tasks().expect("the tasks should be read");
        tasks.into_iter().map(|task| task.state).collect()
    }

    fn state(&self, id: u64) -> TaskState {
        let task = self.store().task(task_id(id));
        task.expect("the task should be read").state
    }

    fn events(&self, id: u64) -> Vec<Event> {
        let events = self.store().events(task_id(id));
        let events = events.expect("the events should be read").into_iter();
        let events = events.map(|recorded| recorded.event);
        events.filter(|event| !is_about_the_branch(event)).collect()
    }

    fn worktree(&self, id: u64) -> PathBuf {
        self.home
            .nook_dir()
            .join(format!("worktrees/app/nook-{id}"))
    }

    /// Kills the daemon with `SIGKILL`.
    fn kill_daemon(&self) {
        let daemon = pid_in_lock(&self.home).expect("a daemon should run");
        kill_process(daemon, Signal::KILL).expect("SIGKILL should be sent");
        wait_until(LONG, || {
            (!is_alive(daemon)).then_some(()).ok_or("still alive")
        });
    }
}

/// One run of a task.
struct Go {
    /// The agent that runs, or `None` for a recheck.
    agent: Option<FakeAgent>,
    /// The names of the gates that fail.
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

/// [`MUST`] with a setup that a test can hold or fail.
fn with_setup() -> String {
    format!("[worktree]\nsetup = '\"$HOME/step.sh\" setup'\n{MUST}")
}

fn writes(path: &str, contents: &str) -> FakeAgent {
    FakeAgent::new().write(path, contents)
}

/// Runs the hook for the start of an agent. Git runs an alias with `!` in a shell.
pub(crate) fn says_it_started() -> Step {
    let nook = env!("CARGO_BIN_EXE_nook");
    let alias = format!(
        "alias.start=!echo '{{\"hook_event_name\":\"SessionStart\"}}' | '{nook}' hook claude-code"
    );
    Step::git(&["-c", &alias, "start"])
}

/// Prints what nook told it, and talks about the form of a note, but leaves none.
fn talks_about_notes() -> Step {
    Step::Stdout(format!("a prompt\n\n{FORM}\nI left no <nook-note> here.\n"))
}

/// Says what it did, and then leaves `note` for the user.
fn leaves_note(note: &str) -> Step {
    Step::Stdout(format!("Done.\n\n<nook-note>\n{note}\n</nook-note>\n"))
}

/// The stored name of every kind of signal. It comes from the error that serde
/// gives for an unknown name, so that a new kind cannot be forgotten here.
fn every_kind() -> Vec<String> {
    let error = serde_json::from_str::<SignalKind>("\"\"").expect_err("no kind has this name");
    let message = error.to_string();
    let (_, expected) = message
        .split_once("expected one of ")
        .unwrap_or_else(|| panic!("the kinds are not listed: {message}"));
    let names = expected.split('`').skip(1).step_by(2);
    names.map(str::to_owned).collect()
}

/// The kind of each signal in `details`.
fn kinds(details: &Value) -> Vec<String> {
    let signals = details["signals"].as_array().expect("signals is an array");
    signals
        .iter()
        .map(|signal| signal["kind"].as_str().expect("a string").to_owned())
        .collect()
}

/// The part of `events`, which are those of one task, since its last run started.
fn last_run(events: &[Event]) -> &[Event] {
    let start = events
        .iter()
        .rposition(|event| matches!(event, Event::StateChanged(change) if change.starts_run()));
    &events[start.unwrap_or(0)..]
}

/// Asserts that the last run in `events`, which are those of a Passed task, gives
/// a reason to trust the task: every gate with `on_fail = "fail"` passed on its
/// commit, the run was judged, and no signal was found or a person approved the
/// commit.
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

/// A file with a test of Ginkgo that calls `function`, such as `It`.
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

/// Runs a task that gets every signal of [`suspicious`].
fn run_suspicious() -> Fixture {
    let (config, agent) = suspicious();
    let fixture = Fixture::new(&config);
    let stop = StopDaemon(&fixture.home);
    fixture.go(&agent_runs(agent, &["must"]));
    fixture.go(&recheck(&["may"]));
    drop(stop);
    fixture
}

/// No task can have every kind at once. A task that changed nothing has no file
/// that a signal could be about, and a task without a gate has no check. So two
/// tasks have them all.
#[test]
fn a_task_with_every_signal_it_can_have_lists_them_all_and_passes_once_approved() {
    let many = run_suspicious();
    let few = Fixture::new(KIND);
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
        assert_trusted(&fixture.events(1));
    }
    found.sort();
    let mut every = every_kind();
    // One needs a second task, and one a base branch that moves.
    let elsewhere = [SignalKind::EarlierTaskChanged, SignalKind::BaseConflict];
    every.retain(|kind| elsewhere.iter().all(|other| kind != other.as_str()));
    every.sort();
    assert_eq!(found, every, "a kind is in neither task, or in both");
}

/// A configuration, and the runs of a task in it.
type Example = (String, Vec<Go>);

/// For each kind of signal, an example that raises only that kind and a similar
/// one that raises none.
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
            // Two commits that cancel each other out.
            once(
                MUST,
                added()
                    .commit("add")
                    .step(Step::delete("added"))
                    .commit("delete"),
            ),
            // A new file without a line.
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
            // It complains and exits with 0.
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
            // The same test with another name.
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
            // The tag is gone again when the agent ends.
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
            // It says that it started, and nothing else.
            once(&format!("{KIND}{MUST}"), added().step(says_it_started())),
        ),
    ]
}

#[test]
fn each_kind_of_signal_is_raised_by_one_example_and_not_by_a_similar_one() {
    let examples = examples();
    let mut covered: Vec<&str> = examples.iter().map(|(kind, ..)| kind.as_str()).collect();
    // It needs a second task, so `tests/transitions.rs` has its example.
    covered.push(SignalKind::EarlierTaskChanged.as_str());
    // It needs a base branch that moves, so `service/scheduler/follow/tests/take_in.rs` of
    // nook-core has its example.
    covered.push(SignalKind::BaseConflict.as_str());
    assert_eq!(covered, every_kind(), "each kind needs one row");

    let check = |kind: SignalKind, (config, runs): &Example, expected: &[&str]| {
        let fixture = Fixture::new(config);
        let _stop = StopDaemon(&fixture.home);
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

/// What `event` says about the history of a task, or `None` for the events that
/// record how a step ran.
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
    let fixture = Fixture::new(MUST);
    let _stop = StopDaemon(&fixture.home);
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
    assert_eq!(fixture.wait_until_ended(1), TaskState::Failed);
    fixture.go(&agent_runs(
        writes("code", "good\n").step(says("a good change")),
        &[],
    ));

    let history: Vec<String> = fixture.events(1).iter().filter_map(line).collect();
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
            &format!("verifying -> needs_review: every check passed, but {nothing}"),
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

#[test]
fn the_same_task_is_judged_the_same_in_two_fresh_directories() {
    let judge = || {
        let fixture = run_suspicious();
        let _stop = StopDaemon(&fixture.home);
        let mut states: Vec<(TaskState, String)> = Vec::new();
        for event in fixture.events(1) {
            if let Event::StateChanged(change) = event {
                states.push((change.to, change.reason));
            }
        }
        let details = fixture.details(1);
        let checks: Vec<Value> = details["checks"]
            .as_array()
            .expect("checks is an array")
            .iter()
            .map(|check| {
                json!([
                    check["step"],
                    check["name"],
                    check["outcome"],
                    check["exit_code"]
                ])
            })
            .collect();
        (
            fixture.repo.head(),
            states,
            details["signals"].clone(),
            details["risk"].clone(),
            checks,
        )
    };

    let first = judge();

    assert_eq!(first.1.last().expect("a state").0, TaskState::NeedsReview);
    assert_eq!(first.3["level"], "high");
    assert_eq!(first.4.len(), 5);
    assert_eq!(judge(), first);
}

/// A fixture whose task 1 failed, because its gate did not pass.
fn failed() -> Fixture {
    let fixture = Fixture::new(&with_setup());
    let stop = StopDaemon(&fixture.home);
    fixture.go(&agent_runs(writes("code", "bad\n"), &["must"]));
    drop(stop);
    assert_eq!(fixture.state(1), TaskState::Failed);
    fixture.set_failing(&[]);
    fixture.set_agent(&writes("code", "good\n"));
    fixture
}

/// Kills the daemon while task 1 is in `state`, and checks the state that it has
/// ended in after the next daemon started.
#[track_caller]
fn assert_after_crash(fixture: &Fixture, state: TaskState, expected: TaskState) {
    assert_eq!(fixture.state(1), state);

    fixture.kill_daemon();
    fixture.nook(&["daemon", "start"], 0);
    for step in ["setup", "agent", "must"] {
        fixture.mark("hold", step, false);
    }

    assert_eq!(fixture.wait_until_ended(1), expected);
    if expected == TaskState::Passed {
        assert_trusted(&fixture.events(1));
    }
}

#[test]
fn a_crash_while_a_retry_is_queued_leaves_it_to_the_next_daemon_to_judge() {
    let fixture = failed();
    let _stop = StopDaemon(&fixture.home);
    fixture.hold("agent");
    fixture.nook(&["run", "a second prompt"], 0);
    fixture.wait_until_at("agent");
    fixture.nook(&["task", "retry", "1"], 0);

    assert_after_crash(&fixture, TaskState::Queued, TaskState::Passed);

    assert_eq!(fixture.state(2), TaskState::Error);
}

#[test]
fn a_crash_while_a_retry_prepares_the_worktree_ends_in_an_error() {
    let fixture = Fixture::new(&with_setup());
    let _stop = StopDaemon(&fixture.home);
    fixture.go(&agent_runs(writes("code", "good\n"), &["setup"]));
    fixture.set_failing(&[]);
    fixture.hold("setup");
    fixture.nook(&["task", "retry", "1"], 0);
    fixture.wait_until_at("setup");

    assert_after_crash(&fixture, TaskState::Preparing, TaskState::Error);
}

#[test]
fn a_crash_while_the_agent_of_a_retry_runs_ends_in_an_error() {
    let fixture = failed();
    let _stop = StopDaemon(&fixture.home);
    fixture.hold("agent");
    fixture.nook(&["task", "retry", "1"], 0);
    fixture.wait_until_at("agent");

    assert_after_crash(&fixture, TaskState::Running, TaskState::Error);
}

/// The retry takes its own snapshot of the refs after the tag exists. The branch of the
/// task itself is no signal.
#[test]
fn a_tag_that_the_agent_created_before_a_crash_needs_a_person_after_a_retry() {
    let fixture = failed();
    let _stop = StopDaemon(&fixture.home);
    let never = fixture.home.path().join("never");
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
    assert_eq!(fixture.wait_until_ended(1), TaskState::Error);

    fixture.go(&agent_runs(writes("code", "good\n"), &[]));

    let details = fixture.details(1);
    assert_eq!(details["state"], "needs_review");
    assert_eq!(kinds(&details), ["ref_changed"]);
    assert_eq!(details["signals"][0]["subject"]["name"], "refs/tags/v1");
}

/// Otherwise the events would grow with the square of the tasks, because the branch of each one
/// stays until it is cleaned.
#[test]
fn the_events_of_a_run_do_not_name_the_branches_of_other_tasks() {
    let fixture = Fixture::new(MUST);
    let _stop = StopDaemon(&fixture.home);
    fixture.set_agent(&writes("code", "good\n"));
    for (id, prompt) in [(1, "the first prompt"), (2, "another one")] {
        fixture.nook(&["run", prompt], 0);
        assert_eq!(fixture.wait_until_ended(id), TaskState::Passed);
    }
    let store = fixture.store();
    let branch = store.task(task_id(1)).expect("the task is there").branch;
    let branches = fixture.repo.git(&["branch", "--list", &branch]);
    assert!(branches.contains(&branch), "it stays: {branches}");

    let events = format!("{:?}", fixture.events(2));

    assert!(!events.contains(&branch), "{branch}: {events}");
}

#[test]
fn a_crash_during_a_recheck_leaves_it_to_the_next_daemon_and_hides_no_changed_result() {
    let fixture = failed();
    let _stop = StopDaemon(&fixture.home);
    fixture.hold("must");
    fixture.nook(&["task", "recheck", "1"], 0);
    fixture.wait_until_at("must");

    assert_after_crash(&fixture, TaskState::Verifying, TaskState::NeedsReview);
    let details = fixture.details(1);
    assert_eq!(details["runs"], 2);
    assert_eq!(kinds(&details), ["result_changed"]);
}

/// Makes the event store refuse every change from a state until it is dropped.
struct Refusal(rusqlite::Connection);

impl Refusal {
    fn of_changes_from(fixture: &Fixture, state: TaskState) -> Self {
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

/// Every check passed and no signal was found, but the daemon is killed before it
/// has recorded that the task passed.
#[test]
fn a_crash_between_the_judgment_and_its_result_lets_the_next_daemon_judge_again() {
    let fixture = failed();
    let _stop = StopDaemon(&fixture.home);
    let refusal = Refusal::of_changes_from(&fixture, TaskState::Verifying);
    fixture.nook(&["task", "retry", "1"], 0);
    wait_until(LONG, || {
        let events = fixture.events(1);
        let judged = matches!(events.last(), Some(Event::RiskJudged(_)));
        judged.then_some(()).ok_or(events)
    });
    assert_eq!(fixture.state(1), TaskState::Verifying);

    fixture.kill_daemon();
    drop(refusal);
    fixture.nook(&["daemon", "start"], 0);

    assert_eq!(fixture.wait_until_ended(1), TaskState::Passed);
    let events = fixture.events(1);
    assert_trusted(&events);
    let commits = |events: &[Event]| {
        let is_commit = |event: &&Event| matches!(event, Event::CommitRecorded(_));
        events.iter().filter(is_commit).count()
    };
    assert_eq!(commits(last_run(&events)), 1);
}

#[test]
fn a_decision_about_a_run_is_refused_once_the_task_ran_again() {
    let fixture = Fixture::new(&format!("{MUST}{MAY}"));
    let _stop = StopDaemon(&fixture.home);
    fixture.go(&agent_runs(FakeAgent::new(), &[]));
    let commit = fixture.details(1)["commit"].clone();
    // The same commit is judged in another way now.
    fixture.go(&recheck(&["may"]));
    assert_eq!(fixture.details(1)["commit"], commit);
    assert_eq!(fixture.state(1), TaskState::NeedsReview);
    let before = fixture.events(1);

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
    assert_eq!(fixture.events(1), before);

    decide(2, approved);
    assert_eq!(fixture.state(1), TaskState::Passed);
}

#[test]
fn a_crash_while_a_task_needs_review_leaves_the_decision_to_the_person() {
    let fixture = Fixture::new(MUST);
    let _stop = StopDaemon(&fixture.home);
    fixture.go(&agent_runs(FakeAgent::new(), &[]));
    // An approval that could not be recorded is none.
    let refusal = Refusal::of_changes_from(&fixture, TaskState::NeedsReview);
    fixture.nook(&["task", "approve", "1"], 1);
    drop(refusal);

    assert_after_crash(&fixture, TaskState::NeedsReview, TaskState::NeedsReview);

    assert_eq!(kinds(&fixture.details(1)), ["nothing_changed"]);
    fixture.nook(&["task", "approve", "1"], 0);
    assert_eq!(fixture.state(1), TaskState::Passed);
    assert_trusted(&fixture.events(1));
}

/// What the agent does in a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Does {
    Change,
    Nothing,
    Fail,
}

/// What a person does with a task. The names are those of the gates that fail.
#[derive(Debug, Clone)]
enum Action {
    /// Runs the task, or retries it if it has run before.
    Run(Does, Vec<&'static str>),
    Recheck(Vec<&'static str>),
    Approve,
    Reject,
    /// Commits to the task branch by hand, without changing a file.
    Commit,
}

/// What the state and the signals of a task should be, from the rules in the
/// issues and not from what nook recorded. Commits are numbered.
#[derive(Debug)]
struct Model {
    state: Option<TaskState>,
    signals: Vec<&'static str>,
    /// The head of the task branch.
    head: u32,
    /// The commit that the last agent left.
    verified: Option<u32>,
    /// The commit that nook recorded last, also if a later run came to none.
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

    /// Applies `action` and returns whether nook has to accept it.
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

/// Applies `actions` to a new task, and checks after each one that nook and the
/// [`Model`] agree and that a Passed task can be trusted. Returns the last state.
fn follow(fixture: &Fixture, actions: &[Action]) -> TaskState {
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

        let state = fixture.wait_until_ended(id);

        let events = fixture.events(id);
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

/// Both ways to pass, and what keeps a task from it.
#[test]
fn a_task_passes_without_a_signal_or_once_its_commit_is_approved() {
    use Action::{Approve, Commit, Recheck, Reject, Run};
    let fixture = Fixture::new(&format!("{MUST}{MAY}"));
    let _stop = StopDaemon(&fixture.home);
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
    let fixture = Fixture::new(&format!("{MUST}{MAY}"));
    let _stop = StopDaemon(&fixture.home);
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
        // The rules themselves are proved in `formal/`. This is about what connects them.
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
