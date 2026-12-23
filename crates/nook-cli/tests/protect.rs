//! Tests of `[[protect]]` and of changes to `nook.toml`, through the binary and
//! the daemon that it starts.

mod common;

use std::fs;
use std::thread;

use common::StopDaemon;
use nook_test_support::{FakeAgent, Step, TempHome, TestRepo, stderr_of};
use serde_json::{Value, json};

const SPECS: &str = "[[protect]]\npaths = [\"docs/spec/**\"]\nreason = \"people approve specs\"\n";

/// The state and the signals of a task whose agent is `agent`, in a repository
/// with `docs/spec/a.md` and `src/a.rs`. `project` and `home` are added to the
/// `nook.toml` of the repository and to `~/.nook/nook.toml`.
fn run(agent: &FakeAgent, project: &str, home: &str) -> (Value, Value) {
    let dir = TempHome::new();
    let agent = agent.write_to(dir.path());
    let repo = TestRepo::init(dir.path().join("repo"));
    repo.git(&["config", "user.name", "Dev"]);
    repo.git(&["config", "user.email", "dev@example.com"]);
    repo.write("docs/spec/a.md", "one\ntwo\nthree\n");
    repo.write("src/a.rs", "");
    repo.write_nook_toml(&format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n{project}",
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

    let ended = nook(&["run", "a prompt", "--wait"]);
    let status = nook(&["status", "1", "--json"]);

    let mut json: Value = serde_json::from_slice(&status.stdout).expect("the output is JSON");
    let task = &mut json["task"];
    let code = if task["state"] == "passed" { 0 } else { 6 };
    assert_eq!(ended.status.code(), Some(code), "{}", stderr_of(&ended));
    (task["state"].take(), task["signals"].take())
}

/// The signal for the file `path`, which rules with `reason` protect.
fn signal(path: &str, reason: &str) -> Value {
    json!({
        "kind": "protected_file_changed",
        "subject": { "type": "file", "path": path },
        "detail": format!("the protected file {path} changed ({reason})"),
    })
}

fn delete(path: &str) -> Step {
    Step::Delete {
        path: path.to_owned(),
    }
}

#[test]
fn a_protected_file_that_is_added_changed_deleted_or_renamed_needs_review() {
    let rename = ["mv", "docs/spec/a.md", "docs/a.md"].map(str::to_owned);
    let cases = [
        (
            FakeAgent::new().write("docs/spec/new/b.md", "x\n"),
            "docs/spec/new/b.md",
        ),
        (
            FakeAgent::new().write("docs/spec/a.md", "x\n"),
            "docs/spec/a.md",
        ),
        (
            FakeAgent::new().step(delete("docs/spec/a.md")),
            "docs/spec/a.md",
        ),
        (
            FakeAgent::new().step(Step::Git(rename.to_vec())),
            "docs/spec/a.md",
        ),
    ];
    thread::scope(|scope| {
        for (agent, path) in cases {
            scope.spawn(move || {
                let (state, signals) = run(&agent, SPECS, "");
                assert_eq!(state, "needs_review", "{agent:?}");
                assert_eq!(signals, json!([signal(path, "people approve specs")]));
            });
        }
    });
}

#[test]
fn a_rule_for_files_that_were_there_lets_a_new_one_pass() {
    let changed = "docs/spec/a.md";
    let rename = ["mv", changed, "docs/spec/z.md"].map(str::to_owned);
    let cases = [
        (FakeAgent::new().write("docs/spec/b.md", "x\n"), None),
        (FakeAgent::new().write(changed, "x\n"), Some(changed)),
        (FakeAgent::new().step(delete(changed)), Some(changed)),
        (
            FakeAgent::new().step(Step::Git(rename.to_vec())),
            Some(changed),
        ),
    ];
    thread::scope(|scope| {
        for (agent, path) in cases {
            scope.spawn(move || {
                let (state, signals) = run(&agent, &format!("{SPECS}added = false\n"), "");
                let expected: Vec<_> = path
                    .map(|path| signal(path, "people approve specs"))
                    .into_iter()
                    .collect();
                assert_eq!(signals, json!(expected), "{agent:?}");
                let needs_review = path.is_some();
                assert_eq!(state == "needs_review", needs_review, "{agent:?}: {state}");
            });
        }
    });
}

#[test]
fn a_changed_nook_toml_needs_review_without_any_rule() {
    let agent = FakeAgent::new().write("nook.toml", "max_parallel = 1\n");
    let (state, signals) = run(&agent, "", "");
    assert_eq!(state, "needs_review");
    let reason = "it sets how Nook runs and checks tasks";
    assert_eq!(signals, json!([signal("nook.toml", reason)]));
}

#[test]
fn an_agent_that_removes_the_rule_does_not_escape_it() {
    let agent = FakeAgent::new()
        .write("nook.toml", "max_parallel = 1\n")
        .write("docs/spec/a.md", "x\n")
        .commit("no more rules");
    let (state, signals) = run(&agent, SPECS, "");
    assert_eq!(state, "needs_review");
    assert_eq!(
        signals,
        json!([
            signal("docs/spec/a.md", "people approve specs"),
            signal("nook.toml", "it sets how Nook runs and checks tasks"),
        ])
    );
}

#[test]
fn a_file_that_no_rule_matches_passes() {
    let agent = FakeAgent::new().write("src/a.rs", "// changed\n");
    let (state, signals) = run(&agent, SPECS, "");
    assert_eq!(state, "passed");
    assert_eq!(signals, json!([]));
}

#[test]
fn the_rules_for_every_project_and_those_of_the_project_apply() {
    let agent = FakeAgent::new()
        .write("docs/spec/a.md", "x\n")
        .write("src/a.rs", "// changed\n");
    let home = "[[protect]]\npaths = [\"src\"]\nreason = \"mine\"\n";
    let (state, signals) = run(&agent, SPECS, home);
    assert_eq!(state, "needs_review");
    assert_eq!(
        signals,
        json!([
            signal("docs/spec/a.md", "people approve specs"),
            signal("src/a.rs", "mine"),
        ])
    );
}
