//! Tests of `nook status`, through the binary and the daemon that it starts.

mod common;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use common::StopDaemon;
use nook_core::event::{
    CheckOutcome, CheckResult, CommitRecorded, DiffSummary, FileChange, TaskCreated,
};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::store::EventStore;
use nook_core::task::{TaskId, TaskState};
use nook_test_support::{FakeAgent, TempHome, TestRepo, assert_golden};
use serde_json::Value;

/// The registered project `app`.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    fn nook(&self, args: &[&str]) -> Output {
        self.home
            .command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(self.repo.path())
            .output()
            .expect("nook should run")
    }

    /// The standard output of a command that succeeds, with a fixed home
    /// directory in place of the temporary one.
    fn stdout(&self, args: &[&str]) -> String {
        let output = self.nook(args);
        assert!(output.status.success(), "{}", stderr_of(&output));
        let home = self.home.path().to_str().expect("the path is UTF-8");
        stdout_of(&output).replace(home, "/home/dev")
    }

    /// Records a task as the daemon would have. Call it while the daemon runs:
    /// one that starts ends the active tasks and starts the queued ones.
    fn record(&self, task: Recorded) -> TaskId {
        let nook = NookDir::new(self.home.nook_dir());
        let mut store = EventStore::open(&nook, &project()).expect("the store should open");
        let id = store
            .create_task(|id| {
                let branch = task
                    .branch
                    .map_or_else(|| format!("nook/{id}"), str::to_owned);
                TaskCreated {
                    worktree: nook.worktrees(&project()).join(branch.replace('/', "-")),
                    branch,
                    state: task.state,
                    reason: task.reason.to_owned(),
                    prompt: None,
                }
            })
            .expect("the task should be created")
            .id;
        if let Some(files) = task.files {
            let commit = CommitRecorded {
                commit: "c0ffee".to_owned(),
                created: !files.is_empty(),
            };
            store.record_commit(id, commit).expect("recorded");
            let diff = DiffSummary {
                base_commit: "ba5e".to_owned(),
                files,
            };
            store.record_diff_summary(id, diff).expect("recorded");
        }
        for check in task.checks {
            store.record_check(id, check).expect("recorded");
        }
        let logs = nook.task_logs(&project(), id);
        fs::create_dir_all(&logs).expect("the log directory should be created");
        for step in task.steps {
            for stream in ["stdout", "stderr"] {
                fs::write(logs.join(format!("{step}.{stream}")), "").expect("a log is written");
            }
        }
        id
    }

    /// Starts the daemon and records one task in each state.
    fn record_every_state(&self) -> Vec<TaskId> {
        self.stdout(&["daemon", "start"]);
        [
            Recorded::new(TaskState::Queued, "waiting for one of 3 slots"),
            Recorded {
                steps: &["setup"],
                ..Recorded::new(TaskState::Preparing, "a slot was free")
            },
            Recorded {
                branch: Some("feature/login"),
                steps: &["setup", "agent"],
                ..Recorded::new(TaskState::Running, "the worktree is ready")
            },
            Recorded {
                files: Some(changed_files()),
                checks: vec![check("fmt", CheckOutcome::Passed, Some(0), 340)],
                steps: &["agent", "check-1", "check-2"],
                ..Recorded::new(TaskState::Verifying, "the agent exited with code 0")
            },
            Recorded {
                files: Some(Vec::new()),
                checks: vec![check("fmt", CheckOutcome::Passed, Some(0), 340)],
                steps: &["agent", "check-1"],
                ..Recorded::new(TaskState::Passed, "every check passed")
            },
            Recorded {
                files: Some(changed_files()),
                checks: vec![
                    check("fmt", CheckOutcome::Passed, Some(0), 340),
                    check("test", CheckOutcome::Failed, Some(101), 12_340),
                    check("lint", CheckOutcome::Failed, None, 50),
                    check("e2e", CheckOutcome::TimedOut, None, 600_000),
                ],
                steps: &["setup", "agent", "check-1", "check-2", "check-3", "check-4"],
                ..Recorded::new(
                    TaskState::Failed,
                    "checks failed: \"test\" exited with code 101, \
                     \"lint\" was killed by signal 9, \"e2e\" timed out after 600s",
                )
            },
            Recorded {
                steps: &["setup"],
                ..Recorded::new(
                    TaskState::Error,
                    "setup exited with code 1:\nno \u{1b}[31mlockfile\n",
                )
            },
            Recorded {
                files: Some(changed_files()),
                steps: &["agent"],
                ..Recorded::new(TaskState::Cleaned, "cleaned by the user")
            },
        ]
        .map(|task| self.record(task))
        .to_vec()
    }
}

/// What is recorded about a task.
struct Recorded {
    branch: Option<&'static str>,
    state: TaskState,
    reason: &'static str,
    files: Option<Vec<FileChange>>,
    checks: Vec<CheckResult>,
    /// The steps that have a log.
    steps: &'static [&'static str],
}

impl Recorded {
    fn new(state: TaskState, reason: &'static str) -> Self {
        Self {
            branch: None,
            state,
            reason,
            files: None,
            checks: Vec::new(),
            steps: &[],
        }
    }
}

fn check(name: &str, outcome: CheckOutcome, exit_code: Option<i32>, millis: u64) -> CheckResult {
    CheckResult {
        name: name.to_owned(),
        outcome,
        exit_code,
        duration: Duration::from_millis(millis),
        commit: "c0ffee".to_owned(),
        base_commit: "ba5e".to_owned(),
        env_hash: "e1".to_owned(),
    }
}

fn changed_files() -> Vec<FileChange> {
    vec![
        FileChange {
            path: "src/lib.rs".to_owned(),
            added: Some(10),
            deleted: Some(2),
        },
        FileChange {
            path: "logo.png".to_owned(),
            added: None,
            deleted: None,
        },
    ]
}

fn project() -> ProjectName {
    "app".parse().expect("the name is valid")
}

fn golden(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name)
}

fn stdout_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn tasks_in_each_state_are_printed_as_text_and_json() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let ids = fixture.record_every_state();

    for (flags, name) in [
        (&[][..], "status.txt"),
        (&["--json"][..], "status-json.txt"),
    ] {
        let mut commands = vec![vec!["status".to_owned()]];
        commands.extend(
            ids.iter()
                .map(|id| vec!["status".to_owned(), id.to_string()]),
        );
        let mut actual = String::new();
        for command in commands {
            let args: Vec<&str> = command
                .iter()
                .map(String::as_str)
                .chain(flags.iter().copied())
                .collect();
            let _ = writeln!(
                actual,
                "$ nook {}\n{}",
                args.join(" "),
                fixture.stdout(&args)
            );
        }
        assert_golden(golden(name), &actual);
    }
}

const JSON_DOCUMENT: &str = include_str!("../../../docs/status-json.md");

#[test]
fn the_documented_json_examples_are_the_real_output() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.stdout(&["daemon", "start"]);
    // The documented project is shown under a name other than its internal one.
    fixture.stdout(&["project", "rename", "Shop API"]);
    fixture.record(Recorded {
        files: Some(changed_files()),
        checks: vec![
            check("test", CheckOutcome::Failed, Some(101), 12_340),
            check("e2e", CheckOutcome::TimedOut, None, 600_000),
        ],
        steps: &["agent", "check-1", "check-2"],
        ..Recorded::new(
            TaskState::Failed,
            "checks failed: \"test\" exited with code 101, \"e2e\" timed out after 600s",
        )
    });
    fixture.record(Recorded {
        branch: Some("feature/login"),
        ..Recorded::new(TaskState::Running, "the worktree is ready")
    });

    let examples: Vec<&str> = JSON_DOCUMENT
        .split("```json\n")
        .skip(1)
        .map(|rest| rest.split("```").next().expect("split yields one part"))
        .collect();

    assert_eq!(
        examples,
        [
            fixture.stdout(&["status", "--json"]),
            fixture.stdout(&["status", "1", "--json"]),
        ],
        "update docs/status-json.md"
    );
}

fn collect_keys(value: &Value, keys: &mut BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                keys.insert(key.clone());
                collect_keys(value, keys);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| collect_keys(item, keys)),
        _ => {}
    }
}

#[test]
fn every_json_field_is_documented() {
    let mut keys = BTreeSet::new();
    for example in JSON_DOCUMENT.split("```json\n").skip(1) {
        let json = example.split("```").next().expect("split yields one part");
        collect_keys(&serde_json::from_str(json).expect("valid JSON"), &mut keys);
    }

    assert!(keys.contains("exit_code"), "{keys:?}");
    for key in keys {
        assert!(JSON_DOCUMENT.contains(&format!("`{key}`")), "{key}");
    }
}

#[test]
fn a_failed_task_names_each_failed_check_and_its_logs() {
    let fixture = Fixture::new();
    let agent = FakeAgent::new()
        .write("added", "x\n")
        .write_to(fixture.home.path());
    fixture.repo.write_nook_toml(&format!(
        "[agent]\ncommand = \"{}\"\n\
         [[gate.check]]\nname = \"fmt\"\ncommand = \"true\"\n\
         [[gate.check]]\nname = \"test\"\ncommand = \"echo broken; exit 9\"\n\
         [[gate.check]]\nname = \"e2e\"\ncommand = \"sleep 600\"\ntimeout = \"1s\"\n",
        agent.path().display()
    ));
    fixture.repo.commit("add nook.toml");
    let _stop = StopDaemon(&fixture.home);
    let run = fixture.nook(&["run", "a prompt", "--wait"]);
    assert_eq!(run.status.code(), Some(4), "{}", stderr_of(&run));

    let text = fixture.stdout(&["status", "1"]);
    let json: Value = serde_json::from_slice(&fixture.nook(&["status", "1", "--json"]).stdout)
        .expect("the output is JSON");

    assert!(text.starts_with("task 1 failed\n"), "{text}");
    for (name, outcome) in [
        ("fmt", "passed in "),
        ("test", "failed with exit code 9 after "),
        ("e2e", "timed out after "),
    ] {
        assert!(
            text.lines().any(|line| line
                .trim_start()
                .strip_prefix(name)
                .is_some_and(|rest| rest.trim_start().starts_with(outcome))),
            "{name}: {text}"
        );
    }
    assert!(text.contains("+1 -0  added\n"), "{text}");
    let log = json["task"]["logs"]
        .as_array()
        .expect("logs is an array")
        .iter()
        .find(|log| log["step"] == json["task"]["checks"][1]["step"])
        .expect("the check has a log");
    let log = log["stdout"].as_str().expect("the path is a string");
    assert_eq!(fs::read_to_string(log).expect("the log exists"), "broken\n");
}

#[test]
fn a_task_that_does_not_exist_is_an_error() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    for args in [&["status", "999"][..], &["status", "999", "--json"][..]] {
        let output = fixture.nook(args);

        assert_eq!(output.status.code(), Some(1), "{}", stderr_of(&output));
        assert_eq!(stdout_of(&output), "");
        assert!(
            stderr_of(&output).contains("no task 999"),
            "{}",
            stderr_of(&output)
        );
    }
}

#[test]
fn a_project_without_tasks_says_so() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    assert_eq!(
        fixture.stdout(&["status"]),
        "the project \"app\" has no tasks\n"
    );
}

#[test]
fn a_project_without_tasks_is_named_by_its_display_name() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.stdout(&["project", "rename", "Shop API"]);

    assert_eq!(
        fixture.stdout(&["status"]),
        "the project \"Shop API\" has no tasks\n"
    );
}

#[test]
fn a_display_name_that_another_project_has_is_followed_by_the_folder() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let other = TestRepo::init(fixture.home.path().join("elsewhere/app"));
    other.write("README", "hi").commit("init");
    let init = fixture
        .home
        .command(env!("CARGO_BIN_EXE_nook"))
        .arg("init")
        .current_dir(other.path())
        .output()
        .expect("nook should run");
    assert!(init.status.success(), "{}", stderr_of(&init));

    assert_eq!(
        fixture.stdout(&["status"]),
        "the project \"app (/home/dev/repo)\" has no tasks\n"
    );
    // The JSON has the names, not the label.
    let json: Value =
        serde_json::from_str(&fixture.stdout(&["status", "--json"])).expect("the output is JSON");
    assert_eq!(json["project"], "app");
    assert_eq!(json["project_name"], "app");
}
