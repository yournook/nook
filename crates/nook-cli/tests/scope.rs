//! Tests of `nook run --scope`, through the binary and the daemon.
//! They protect `docs/security-model.md#what-nook-protects`,
//! "A change with high risk needs a person."

mod common;

use std::process::{Output, Stdio};

use common::{LONG, StopDaemon};
use nook_test_support::{
    FakeAgent, TempHome, TestRepo, run_until_stopped, stderr_of, stdout_of, wait_until,
};
use serde_json::{Value, json};

/// The registered project `app` with one slot. Its first agent changes
/// `Cargo.toml` and `src/a.rs`, and the agent `slow` does not end by itself.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let agent = FakeAgent::new()
            .write("Cargo.toml", "[package]\n")
            .write("src/a.rs", "// new\n")
            .write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "max_parallel = 1\n\
             [[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [[agent]]\nname = \"slow\"\ncommand = \"/bin/sh\"\n\
             args = [\"-c\", \"exec {}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            agent.path().display(),
            run_until_stopped()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    fn nook(&self, args: &[&str]) -> Output {
        self.home
            .command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(self.repo.path())
            .stdin(Stdio::null())
            .output()
            .expect("nook should run")
    }

    /// Runs `nook` with `args`, which must exit with code 0, and returns what it
    /// prints.
    #[track_caller]
    fn nook_ok(&self, args: &[&str]) -> String {
        let output = self.nook(args);
        assert!(output.status.success(), "{output:?}");
        stdout_of(&output)
    }

    /// The task `id` in the JSON output of `nook status`.
    fn task(&self, id: &str) -> Value {
        let text = self.nook_ok(&["status", id, "--json"]);
        let mut json: Value = serde_json::from_str(&text).expect("the output is JSON");
        json["task"].take()
    }

    fn wait_for_state(&self, id: &str, state: &str) {
        wait_until(LONG, || {
            let task = self.task(id);
            if task["state"] == state {
                Ok(())
            } else {
                Err(task)
            }
        });
    }

    /// Checks that task `id` needs review, only because `Cargo.toml` is outside
    /// the scope `src/**`.
    #[track_caller]
    fn assert_cargo_toml_is_outside(&self, id: &str) {
        let task = self.task(id);
        assert_eq!(task["state"], "needs_review", "{task}");
        assert_eq!(
            task["signals"],
            json!([{
                "kind": "high_risk",
                "subject": { "type": "file", "path": "Cargo.toml" },
                "detail":
                    "the risk is high because Cargo.toml changed (outside the scope src/**)",
            }])
        );
    }
}

#[test]
fn a_task_that_changes_a_file_outside_its_scope_needs_review_and_names_only_that_file() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    let run = fixture.nook(&["run", "a prompt", "--wait", "--scope", "src/**"]);

    assert_eq!(run.status.code(), Some(6), "{run:?}");
    fixture.assert_cargo_toml_is_outside("1");
    assert_eq!(
        fixture.task("1")["risk"],
        json!({
            "level": "high",
            "rules": [
                { "level": "high", "reason": "outside the scope src/**", "files": ["Cargo.toml"] },
            ],
        })
    );
    let text = fixture.nook_ok(&["status", "1"]);
    assert!(
        text.contains("\nrisk high\n  high  outside the scope src/**: Cargo.toml\n"),
        "{text}"
    );
}

#[test]
fn a_task_passes_if_each_changed_file_is_inside_one_of_its_patterns() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    fixture.nook_ok(&[
        "run",
        "a prompt",
        "--wait",
        "--scope",
        "src/**",
        "--scope",
        "Cargo.toml",
    ]);

    let task = fixture.task("1");
    assert_eq!(task["state"], "passed");
    assert_eq!(task["scope"], json!(["src/**", "Cargo.toml"]));
    assert_eq!(task["risk"], json!({ "level": "low", "rules": [] }));
    let text = fixture.nook_ok(&["status", "1"]);
    let scope = text.lines().find(|line| line.starts_with("  scope "));
    let scope: Vec<_> = scope.unwrap_or_default().split_whitespace().collect();
    assert_eq!(scope, ["scope", "src/**,", "Cargo.toml"], "{text}");
}

#[test]
fn a_task_without_a_scope_has_no_signal() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    fixture.nook_ok(&["run", "a prompt", "--wait"]);

    let task = fixture.task("1");
    assert_eq!(task["state"], "passed");
    assert_eq!(task["scope"], json!([]));
    assert_eq!(task["signals"], json!([]));
}

#[test]
fn an_invalid_pattern_is_refused_and_creates_no_task() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    let run = fixture.nook(&["run", "a prompt", "--scope", "src/**", "--scope", "/docs"]);

    assert_eq!(run.status.code(), Some(2), "{run:?}");
    let error = stderr_of(&run);
    assert!(
        error.contains("invalid pattern \"/docs\": must be relative to the root"),
        "{error}"
    );
    assert_eq!(
        fixture.nook_ok(&["status"]),
        "the project \"app\" has no tasks\n"
    );
}

#[test]
fn the_scope_still_applies_after_a_restart_of_the_daemon_and_in_a_recheck() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.nook_ok(&["run", "a prompt", "--agent", "slow"]);
    let queued = fixture.nook_ok(&["run", "a prompt", "--scope", "src/**"]);
    assert!(queued.starts_with("queued task 2 "), "{queued}");

    fixture.nook_ok(&["daemon", "stop"]);
    fixture.nook_ok(&["daemon", "start"]);

    fixture.wait_for_state("2", "needs_review");
    fixture.assert_cargo_toml_is_outside("2");

    fixture.nook_ok(&["task", "recheck", "2"]);
    fixture.wait_for_state("2", "needs_review");
    assert_eq!(fixture.task("2")["runs"], 2);
    fixture.assert_cargo_toml_is_outside("2");
}
