//! Tests of `[[risk.rule]]`, through the binary and the daemon that it starts.
//! They protect `docs/security-model.md#what-nook-protects`,
//! "A change with high risk needs a person."

mod common;

use std::fs;

use common::StopDaemon;
use nook_test_support::{FakeAgent, TempHome, TestRepo, stderr_of, stdout_of};
use serde_json::{Value, json};

fn rule(path: &str, level: &str, reason: &str) -> String {
    format!("[[risk.rule]]\npaths = [\"{path}\"]\nlevel = \"{level}\"\nreason = \"{reason}\"\n")
}

/// What `nook status 1` says as text and as JSON about a task that changed
/// `Cargo.lock` and `src/a.rs`. `gate` is the command of the only gate.
/// `project` and `home` are added to the `nook.toml` of the repository and to
/// `~/.nook/nook.toml`.
fn run(gate: &str, project: &str, home: &str) -> (String, Value) {
    let dir = TempHome::new();
    let agent = FakeAgent::new()
        .write("Cargo.lock", "new\n")
        .write("src/a.rs", "// new\n")
        .write_to(dir.path());
    let repo = TestRepo::init(dir.path().join("repo"));
    repo.set_user();
    repo.write_nook_toml(&format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"{gate}\"\n{project}",
        agent.path().display()
    ));
    repo.commit("initial commit");
    dir.register_project("app", repo.path());
    fs::write(dir.nook_dir().join("nook.toml"), home).expect("the file is written");
    let _stop = StopDaemon(&dir);
    let nook = |args: &[&str]| {
        dir.command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(repo.path())
            .output()
            .expect("nook should run")
    };

    nook(&["run", "a prompt", "--wait"]);
    let text = nook(&["status", "1"]);
    assert!(text.status.success(), "{}", stderr_of(&text));
    let status = nook(&["status", "1", "--json"]);
    let mut json: Value = serde_json::from_slice(&status.stdout).expect("the output is JSON");
    (stdout_of(&text), json["task"].take())
}

#[test]
fn a_task_with_high_risk_needs_review_and_names_the_file_the_level_and_the_reason() {
    let (text, task) = run("true", &rule("Cargo.lock", "high", "dependency change"), "");
    assert_eq!(task["state"], "needs_review");
    assert_eq!(
        task["risk"],
        json!({
            "level": "high",
            "rules": [
                { "level": "high", "reason": "dependency change", "files": ["Cargo.lock"] },
            ],
        })
    );
    assert_eq!(
        task["signals"],
        json!([{
            "kind": "high_risk",
            "subject": { "type": "file", "path": "Cargo.lock" },
            "detail": "the risk is high because Cargo.lock changed (dependency change)",
        }])
    );
    assert!(
        text.contains("\nrisk high\n  high  dependency change: Cargo.lock\n"),
        "{text}"
    );
}

#[test]
fn a_task_with_medium_risk_passes_and_still_shows_the_level_and_the_reason() {
    let (text, task) = run(
        "true",
        &rule("Cargo.lock", "medium", "dependency change"),
        "",
    );
    assert_eq!(task["state"], "passed");
    assert_eq!(task["risk"]["level"], "medium");
    assert_eq!(task["risk"]["rules"][0]["reason"], "dependency change");
    assert_eq!(task["signals"], json!([]));
    assert!(
        text.contains("\nrisk medium\n  medium  dependency change: Cargo.lock\n"),
        "{text}"
    );
}

#[test]
fn a_task_that_no_rule_matches_has_low_risk() {
    let (text, task) = run("true", &rule("docs/**", "high", "docs"), "");
    assert_eq!(task["state"], "passed");
    assert_eq!(task["risk"], json!({ "level": "low", "rules": [] }));
    assert!(text.contains("\nrisk low\n"), "{text}");
}

#[test]
fn a_failed_check_fails_the_task_whatever_the_risk() {
    let (_, task) = run(
        "false",
        &rule("Cargo.lock", "high", "dependency change"),
        "",
    );
    assert_eq!(task["state"], "failed");
    assert_eq!(task["risk"], Value::Null);
    assert_eq!(task["signals"], json!([]));
}

#[test]
fn the_rules_for_every_project_and_those_of_the_project_apply() {
    let (_, task) = run(
        "true",
        &rule("src/**", "medium", "code"),
        &rule("Cargo.lock", "high", "dependency change"),
    );
    assert_eq!(task["state"], "needs_review");
    assert_eq!(
        task["risk"]["rules"],
        json!([
            { "level": "high", "reason": "dependency change", "files": ["Cargo.lock"] },
            { "level": "medium", "reason": "code", "files": ["src/a.rs"] },
        ])
    );
}
