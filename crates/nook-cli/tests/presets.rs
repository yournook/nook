//! The first tasks of a JavaScript and of a Go project, with the file that `nook init` wrote.
//!
//! Scripts stand for `npm`, `go`, and `gofmt`, because a machine that builds Nook may not have
//! them. Each one refuses arguments that the real program would not get.

mod common;

use crate::judgment::says_it_started;
use common::StopDaemon;
use nook_test_support::{FakeAgent, TempHome, TestRepo, stderr_of, write_executable};
use serde_json::Value;

const NPM: &str = r#"#!/bin/sh
case "$*" in
    ci) mkdir node_modules ;;
    'run lint') test -d node_modules && ! grep 'var ' index.js ;;
    'run test') test "$CI" = true && grep -q 'a + b' index.js ;;
    *) exit 64 ;;
esac
"#;

const GO: &str = r#"#!/bin/sh
case "$*" in
    'mod download' | 'vet ./...') ;;
    'test ./...') grep -q 'a + b' add.go ;;
    *) exit 64 ;;
esac
"#;

/// Like the real one, it exits with 0 also if it lists a file.
const GOFMT: &str = r#"#!/bin/sh
test "$#" = 2 && test "$1" = -l || exit 64
grep -l '^  ' "$2"
exit 0
"#;

/// The state of a task that writes `content` to `file` in a project with `files`, and the name
/// and the outcome of each check. The project gets its `nook.toml` from `nook init`.
fn first_task(files: &[(&str, &str)], file: &str, content: &str) -> (String, Vec<String>) {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.git(&["config", "user.name", "Dev"]);
    repo.git(&["config", "user.email", "dev@example.com"]);
    for (name, content) in files {
        repo.write(name, content);
    }
    let agent = FakeAgent::new()
        .step(says_it_started())
        .write(file, content)
        .write_to(home.path());
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).expect("the directory should be created");
    let claude = format!("#!/bin/sh\nexec '{}' \"$@\"\n", agent.path().display());
    for (name, script) in [
        ("claude", &*claude),
        ("npm", NPM),
        ("go", GO),
        ("gofmt", GOFMT),
        // The sandbox of the agent needs them on Linux.
        ("bwrap", "#!/bin/sh\n"),
        ("socat", "#!/bin/sh\n"),
    ] {
        write_executable(&bin.join(name), script);
    }
    let path = std::env::var("PATH").expect("PATH is set");
    let settings = format!("[env]\nPATH = '{}:{path}'\n", bin.display());
    std::fs::create_dir_all(home.nook_dir()).expect("the directory should be created");
    std::fs::write(home.nook_dir().join("nook.toml"), settings).expect("it should be written");
    let nook = |args: &[&str]| {
        let mut command = home.command(env!("CARGO_BIN_EXE_nook"));
        let output = command.args(args).current_dir(repo.path()).output();
        output.expect("nook should run")
    };
    let created = nook(&["init"]);
    assert!(created.status.success(), "{}", stderr_of(&created));
    repo.commit("start");
    let _stop = StopDaemon(&home);

    nook(&["run", "a prompt", "--wait"]);

    let status = nook(&["status", "1", "--json"]);
    let json: Value = serde_json::from_slice(&status.stdout).expect("the output is JSON");
    let task = &json["task"];
    let text = |value: &Value| value.as_str().expect("it is a text").to_owned();
    let checks = task["checks"].as_array().expect("there are checks");
    let checks = checks
        .iter()
        .map(|check| format!("{} {}", text(&check["name"]), text(&check["outcome"])));
    (text(&task["state"]), checks.collect())
}

#[test]
fn a_task_of_a_javascript_project_passes_and_one_with_a_mistake_fails() {
    let files = [
        (
            "package.json",
            r#"{"scripts": {"lint": "eslint .", "test": "vitest"}}"#,
        ),
        ("package-lock.json", "{}"),
        (".gitignore", "node_modules\n"),
    ];
    for (content, state, checks) in [
        (
            "export const add = (a, b) => a + b;\n",
            "passed",
            ["lint passed", "test passed"],
        ),
        (
            "export const add = (a, b) => a - b;\n",
            "failed",
            ["lint passed", "test failed"],
        ),
    ] {
        let (ended, found) = first_task(&files, "index.js", content);
        assert_eq!(found, checks);
        assert_eq!(ended, state);
    }
}

#[test]
fn a_task_of_a_go_project_passes_and_one_with_a_mistake_fails() {
    // `old.go` is not formatted, but no task touches it.
    let files = [
        ("go.mod", "module example.com/small\n"),
        ("old.go", "package small\n\nfunc Old() {\n  return\n}\n"),
    ];
    for (line, state, checks) in [
        (
            "\treturn a + b",
            "passed",
            ["fmt passed", "vet passed", "test passed"],
        ),
        (
            "  return a + b",
            "failed",
            ["fmt failed", "vet passed", "test passed"],
        ),
        (
            "\treturn a - b",
            "failed",
            ["fmt passed", "vet passed", "test failed"],
        ),
    ] {
        let content = format!("package small\n\nfunc Add(a, b int) int {{\n{line}\n}}\n");
        let (ended, found) = first_task(&files, "add.go", &content);
        assert_eq!(found, checks);
        assert_eq!(ended, state);
    }
}
