//! Tests of `nook run --scope`, through the binary and the daemon.
//! They protect `docs/security-model.md#what-nook-protects`,
//! "A change with high risk needs a person."

mod common;

use common::project::{FAKE, Project};
use nook_test_support::{FakeAgent, TempHome, run_until_stopped, stderr_of};
use serde_json::json;

impl Project {
    fn new() -> Self {
        let agent = FakeAgent::new()
            .write("Cargo.toml", "[package]\n")
            .write("src/a.rs", "// new\n");
        let home = TempHome::new();
        let _ = agent.write_to(home.path());
        let settings = format!(
            "max_parallel = 1\n{FAKE}\
             [[agent]]\nname = \"slow\"\ncommand = \"/bin/sh\"\n\
             args = [\"-c\", \"exec {}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            run_until_stopped()
        );
        Self::create(home, &[], &settings)
    }

    /// Checks that task `id` needs review, only because `Cargo.toml` is outside
    /// the scope `src/**`.
    #[track_caller]
    fn assert_cargo_toml_is_outside(&self, id: u64) {
        let task = self.details(id);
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
    let fixture = Project::new();

    let _run = fixture.nook(&["run", "a prompt", "--wait", "--scope", "src/**"], 6);
    fixture.assert_cargo_toml_is_outside(1);
    assert_eq!(
        fixture.details(1)["risk"],
        json!({
            "level": "high",
            "rules": [
                { "level": "high", "reason": "outside the scope src/**", "files": ["Cargo.toml"] },
            ],
        })
    );
    let text = fixture.prints(&["status", "1"]);
    assert!(
        text.contains("\nrisk high\n  high  outside the scope src/**: Cargo.toml\n"),
        "{text}"
    );
}

#[test]
fn a_task_passes_if_each_changed_file_is_inside_one_of_its_patterns() {
    let fixture = Project::new();

    fixture.prints(&[
        "run",
        "a prompt",
        "--wait",
        "--scope",
        "src/**",
        "--scope",
        "Cargo.toml",
    ]);

    let task = fixture.details(1);
    assert_eq!(task["state"], "passed");
    assert_eq!(task["scope"], json!(["src/**", "Cargo.toml"]));
    assert_eq!(task["risk"], json!({ "level": "low", "rules": [] }));
    let text = fixture.prints(&["status", "1"]);
    let scope = text.lines().find(|line| line.starts_with("  scope "));
    let scope: Vec<_> = scope.unwrap_or_default().split_whitespace().collect();
    assert_eq!(scope, ["scope", "src/**,", "Cargo.toml"], "{text}");
}

#[test]
fn a_task_without_a_scope_has_no_signal() {
    let fixture = Project::new();

    fixture.prints(&["run", "a prompt", "--wait"]);

    let task = fixture.details(1);
    assert_eq!(task["state"], "passed");
    assert_eq!(task["scope"], json!([]));
    assert_eq!(task["signals"], json!([]));
}

#[test]
fn an_invalid_pattern_is_refused_and_creates_no_task() {
    let fixture = Project::new();

    let run = fixture.nook(
        &["run", "a prompt", "--scope", "src/**", "--scope", "/docs"],
        2,
    );
    let error = stderr_of(&run);
    assert!(
        error.contains("invalid pattern \"/docs\": must be relative to the root"),
        "{error}"
    );
    assert_eq!(
        fixture.prints(&["status"]),
        "the project \"app\" has no tasks\n"
    );
}

#[test]
fn the_scope_still_applies_after_a_restart_of_the_daemon_and_in_a_recheck() {
    let fixture = Project::new();
    fixture.prints(&["run", "a prompt", "--agent", "slow"]);
    let queued = fixture.prints(&["run", "a prompt", "--scope", "src/**"]);
    assert!(queued.starts_with("queued task 2 "), "{queued}");

    fixture.prints(&["daemon", "stop"]);
    fixture.prints(&["daemon", "start"]);

    fixture.wait_for_state(2, "needs_review");
    fixture.assert_cargo_toml_is_outside(2);

    fixture.prints(&["task", "recheck", "2"]);
    fixture.wait_for_state(2, "needs_review");
    assert_eq!(fixture.details(2)["runs"], 2);
    fixture.assert_cargo_toml_is_outside(2);
}
