//! The gate for mutation testing that `nook init` writes as a comment for a Rust
//! project, with the real `cargo mutants`.
//!
//! The test is ignored unless it is asked for, because it needs
//! `cargo-mutants`. CI installs a pinned version of it.

#[path = "common/cargo.rs"]
mod cargo;
mod common;

use std::fs;

use cargo::{tools, write_small_crate};
use common::StopDaemon;
use nook_core::init::Preset;
use nook_test_support::{FakeAgent, TempHome, TestRepo, stderr_of, stdout_of};
use serde_json::Value;

/// What the agent adds, without and with a test.
const FUNCTION: &str = "pub fn triple(x: i32) -> i32 {\n    x * 3\n}\n";
const TEST: &str = "\n#[test]\nfn triples() {\n    assert_eq!(triple(2), 6);\n}\n";

#[test]
#[ignore = "needs cargo-mutants: cargo install cargo-mutants --locked"]
fn a_function_without_a_test_needs_review_and_one_with_a_test_passes() {
    let rust = Preset::named("rust").expect("there is such a kind");
    let gate = rust.review_gate.expect("Rust has the gate");
    for (added, exit_code, state) in [
        (FUNCTION.to_owned(), 6, "needs_review"),
        (format!("{FUNCTION}{TEST}"), 0, "passed"),
    ] {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        write_small_crate(&repo);
        let agent = FakeAgent::new()
            .write("src/lib.rs", &added)
            .write_to(home.path());
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [[gate]]\nname = \"test\"\ncommand = \"cargo test\"\n{gate}\n{}",
            agent.path().display(),
            tools(""),
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        let _stop = StopDaemon(&home);
        let nook = |args: &[&str]| {
            home.command(env!("CARGO_BIN_EXE_nook"))
                .args(args)
                .current_dir(repo.path())
                .output()
                .expect("nook should run")
        };

        let run = nook(&["run", "a prompt", "--wait"]);

        let log = stdout_of(&nook(&["task", "log", "1", "mutants"]));
        let shown = format!("{}{}{log}", stdout_of(&run), stderr_of(&run));
        assert_eq!(run.status.code(), Some(exit_code), "{shown}");
        let json: Value = serde_json::from_slice(&nook(&["status", "1", "--json"]).stdout)
            .expect("the output is JSON");
        let task = &json["task"];
        assert_eq!(task["state"], state, "{shown}");
        assert_eq!(task["checks"][1]["on_fail"], "review");
        let missed = log
            .lines()
            .any(|line| line.contains("MISSED") && line.contains("triple"));
        assert_eq!(missed, state == "needs_review", "{shown}");
        if missed {
            assert_eq!(task["checks"][1]["exit_code"], 2);
            let text = stdout_of(&nook(&["status", "1"]));
            assert!(text.contains("logs/1/check-2.{stdout,stderr}"), "{text}");
        }
        let files = home.nook_dir().join("projects/app/logs/1/check-2.files");
        assert!(files.join("mutants.out").is_dir(), "{shown}");

        let clean = nook(&["task", "clean", "1"]);
        assert!(clean.status.success(), "{}", stderr_of(&clean));
        assert!(!home.nook_dir().join("worktrees/app/nook-1").exists());
        // The files stay with the logs and go with them.
        assert!(fs::exists(&files).expect("the path should be checked"));
        let deleted = nook(&["task", "delete-logs", "1"]);
        assert!(deleted.status.success(), "{}", stderr_of(&deleted));
        assert!(!fs::exists(&files).expect("the path should be checked"));
    }
}
