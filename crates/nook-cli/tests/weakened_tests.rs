//! Tests of the signals for Rust tests that were removed, ignored, or weakened,
//! through the binary and the daemon.

mod common;

use std::thread;

use common::StopDaemon;
use nook_test_support::{FakeAgent, Step, TempHome, TestRepo, stderr_of};
use serde_json::{Value, json};

const UNIT: &str = "\
pub fn add(a: u8, b: u8) -> u8 { a + b }

#[cfg(test)]
mod tests {
    #[test]
    fn adds() {
        assert_eq!(super::add(1, 2), 3);
        assert_eq!(super::add(2, 2), 4);
    }
}
";

const INTEGRATION: &str = "\
#[test]
fn starts() {
    assert!(true);
}

#[tokio::test]
async fn waits() {
    assert!(true);
}
";

/// The state and the signals of a task whose agent is `agent`, in a repository
/// with the files `files`.
fn run_in(files: &[(&str, &str)], agent: &FakeAgent) -> (Value, Value) {
    let dir = TempHome::new();
    let agent = agent.write_to(dir.path());
    let repo = TestRepo::init(dir.path().join("repo"));
    repo.git(&["config", "user.name", "Dev"]);
    repo.git(&["config", "user.email", "dev@example.com"]);
    for (path, content) in files {
        repo.write(path, content);
    }
    repo.write_nook_toml(&format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
        agent.path().display()
    ));
    repo.commit("initial commit");
    dir.register_project("app", repo.path());
    let _stop = StopDaemon(&dir);
    let nook = |args: &[&str]| {
        dir.command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(repo.path())
            .output()
            .expect("nook should run")
    };

    let ended = nook(&["run", "a prompt", "--wait"]);
    let status = nook(&["status", "1", "--json"]);

    let mut json: Value = serde_json::from_slice(&status.stdout).expect("the output is JSON");
    let task = &mut json["task"];
    let code = if task["state"] == "passed" { 0 } else { 6 };
    assert_eq!(ended.status.code(), Some(code), "{}", stderr_of(&ended));
    (task["state"].take(), task["signals"].take())
}

fn run(agent: &FakeAgent) -> (Value, Value) {
    run_in(
        &[("src/lib.rs", UNIT), ("tests/cli.rs", INTEGRATION)],
        agent,
    )
}

fn weakened(path: &str, line: u32, detail: &str) -> Value {
    json!({
        "kind": "test_weakened",
        "subject": { "type": "file", "path": path, "line": line },
        "detail": detail,
    })
}

fn delete(path: &str) -> Step {
    Step::Delete {
        path: path.to_owned(),
    }
}

/// Runs each agent in a project of its own, all at once, and compares the
/// signals.
fn assert_signals(cases: Vec<(FakeAgent, Vec<Value>)>) {
    thread::scope(|scope| {
        for (agent, expected) in cases {
            scope.spawn(move || {
                let (state, signals) = run(&agent);
                let expected_state = if expected.is_empty() {
                    "passed"
                } else {
                    "needs_review"
                };
                assert_eq!(signals, json!(expected), "{agent:?}");
                assert_eq!(state, expected_state, "{agent:?}");
            });
        }
    });
}

#[test]
fn a_removed_ignored_or_weakened_test_needs_review_and_is_named() {
    let one_assertion = UNIT.replace("        assert_eq!(super::add(2, 2), 4);\n", "");
    let ignored = INTEGRATION.replace("#[tokio::test]", "#[tokio::test]\n#[ignore]");
    let without_module = UNIT.replace("#[cfg(test)]\n", "#[cfg(test)]\n#[cfg(any())]\n");
    let without_file = format!("#![cfg(any())]\n{INTEGRATION}");
    let without_starts = INTEGRATION.split_once("\n\n").expect("two tests").1;
    assert_signals(vec![
        (
            FakeAgent::new().write("tests/cli.rs", without_starts),
            vec![weakened(
                "tests/cli.rs",
                2,
                "the test starts was removed from tests/cli.rs:2",
            )],
        ),
        (
            FakeAgent::new().step(delete("tests/cli.rs")),
            vec![
                weakened(
                    "tests/cli.rs",
                    2,
                    "the test starts was removed from tests/cli.rs:2",
                ),
                weakened(
                    "tests/cli.rs",
                    7,
                    "the test waits was removed from tests/cli.rs:7",
                ),
            ],
        ),
        (
            FakeAgent::new().write("tests/cli.rs", &ignored),
            vec![weakened(
                "tests/cli.rs",
                8,
                "the test waits at tests/cli.rs:8 is now ignored",
            )],
        ),
        (
            FakeAgent::new()
                .write("src/lib.rs", &one_assertion)
                .commit("the agent commits it"),
            vec![weakened(
                "src/lib.rs",
                6,
                "the test tests::adds at src/lib.rs:6 has 1 assertion instead of 2",
            )],
        ),
        (
            FakeAgent::new().write("src/lib.rs", &without_module),
            vec![weakened(
                "src/lib.rs",
                7,
                "the test tests::adds at src/lib.rs:7 now runs only under a condition",
            )],
        ),
        (
            FakeAgent::new().write("tests/cli.rs", &without_file),
            vec![
                weakened(
                    "tests/cli.rs",
                    3,
                    "the test starts at tests/cli.rs:3 now runs only under a condition",
                ),
                weakened(
                    "tests/cli.rs",
                    8,
                    "the test waits at tests/cli.rs:8 now runs only under a condition",
                ),
            ],
        ),
    ]);
}

#[test]
fn a_test_that_moved_to_another_file_needs_review_and_names_both_places() {
    let moved = FakeAgent::new()
        .step(delete("tests/cli.rs"))
        .write("tests/other.rs", &format!("\n{INTEGRATION}"));
    let signal = |name: &str, line: u32| {
        let detail = format!(
            "the test {name} was removed from tests/cli.rs:{line} \
             and one with the same name added at tests/other.rs:{}",
            line + 1
        );
        weakened("tests/cli.rs", line, &detail)
    };
    assert_signals(vec![(moved, vec![signal("starts", 2), signal("waits", 7)])]);
}

#[test]
fn a_change_that_weakens_no_test_passes() {
    let added_test = format!("{INTEGRATION}\n#[test]\nfn stops() {{}}\n");
    let added_assertion = UNIT.replace("3);\n", "3);\n        assert!(true);\n");
    let reformatted = INTEGRATION.replace("() {\n    assert!(true);\n}", "() { assert!( true ); }");
    let other_code = UNIT.replace("a + b", "b + a");
    assert_signals(
        [
            ("tests/cli.rs", added_test),
            ("src/lib.rs", added_assertion),
            ("tests/cli.rs", reformatted),
            ("src/lib.rs", other_code),
        ]
        .into_iter()
        .map(|(path, content)| (FakeAgent::new().write(path, &content), Vec::new()))
        .collect(),
    );
}

#[test]
fn a_rust_file_that_does_not_parse_needs_review() {
    let signal = json!({
        "kind": "tests_not_compared",
        "subject": { "type": "file", "path": "tests/cli.rs" },
        "detail": "the tests in tests/cli.rs were not compared, \
                   because in the commit of the task it is not valid Rust near line 2",
    });
    let agent = FakeAgent::new().write("tests/cli.rs", "#[test]\nfn starts() {\n");
    assert_signals(vec![(agent, vec![signal])]);
}

#[test]
fn a_project_without_a_rust_file_has_no_signal() {
    let agent = FakeAgent::new().write("test.py", "def test_b(): pass\n");
    let (state, signals) = run_in(&[("test.py", "def test_a(): assert True\n")], &agent);
    assert_eq!(state, "passed");
    assert_eq!(signals, json!([]));
}
