//! The first tasks of small projects of each kind, with the file that `nook init` wrote.
//!
//! Scripts stand for `npm`, `go`, `gofmt`, `bundle`, `bin/rails`, and `uv`, because a machine
//! that builds Nook may not have them. Each one refuses arguments that the real program would
//! not get.

mod common;

use std::path::Path;
use std::process::{Command, Stdio};

use crate::judgment::says_it_started;
use common::{StopDaemon, bash};
use nook_test_support::{
    Cli, FakeAgent, FakeCli, TempHome, TestRepo, stderr_of, wait_until_exists, write_executable,
};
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

const BUNDLE: &str = r#"#!/bin/sh
case "$*" in
    install) ;;
    'exec rubocop --force-exclusion ./app/add.rb') ! grep "'" app/add.rb ;;
    *) exit 64 ;;
esac
"#;

const UV: &str = r#"#!/bin/sh
case "$*" in
    'sync --locked') mkdir .venv ;;
    'run --locked ruff check') test -d .venv ;;
    'run --locked ruff format --check --force-exclude ./add.py') ! grep "'" add.py ;;
    'run --locked pytest') grep -q 'a + b' add.py ;;
    *) exit 64 ;;
esac
"#;

/// A repository with the `nook.toml` that `nook init` wrote for it. Its agent writes one file.
struct Project {
    home: TempHome,
    repo: TestRepo,
}

impl Project {
    /// `prepare` writes the files of the project.
    fn new(prepare: impl FnOnce(&TempHome, &TestRepo), file: &str, content: &str) -> Self {
        let home = TempHome::new();
        let agent = FakeAgent::new()
            .step(says_it_started())
            .write(file, content)
            .write_to(home.path());
        Self::with(home, agent.path(), prepare)
    }

    /// The same with the program `agent` in place of `claude`.
    fn with(home: TempHome, agent: &Path, prepare: impl FnOnce(&TempHome, &TestRepo)) -> Self {
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        prepare(&home, &repo);
        let bin = home.path().join("bin");
        std::fs::create_dir(&bin).expect("the directory should be created");
        let claude = format!("#!/bin/sh\nexec '{}' \"$@\"\n", agent.display());
        for (name, script) in [
            ("claude", &*claude),
            ("npm", NPM),
            ("go", GO),
            ("gofmt", GOFMT),
            ("bundle", BUNDLE),
            ("uv", UV),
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
        let project = Self { home, repo };
        let created = project.nook(&["init"]).output();
        let created = created.expect("nook should run");
        assert!(created.status.success(), "{}", stderr_of(&created));
        project.repo.commit("start");
        project
    }

    fn nook(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(self.repo.path());
        command
    }

    /// The `task` of `nook status <id> --json`.
    fn details(&self, id: &str) -> Value {
        let status = self.nook(&["status", id, "--json"]).output();
        let status = status.expect("nook should run");
        let mut json: Value = serde_json::from_slice(&status.stdout).expect("the output is JSON");
        json["task"].take()
    }

    /// The state of the task `id`, and the name and the outcome of each check.
    fn ended(&self, id: &str) -> (String, Vec<String>) {
        let task = self.details(id);
        let text = |value: &Value| value.as_str().expect("it is a text").to_owned();
        let checks = task["checks"].as_array().expect("there are checks");
        let checks = checks
            .iter()
            .map(|check| format!("{} {}", text(&check["name"]), text(&check["outcome"])));
        (text(&task["state"]), checks.collect())
    }
}

/// The state of a task that writes `content` to `file` in a project with `files`, and the name
/// and the outcome of each check.
fn first_task(files: &[(&str, &str)], file: &str, content: &str) -> (String, Vec<String>) {
    let write = |_: &TempHome, repo: &TestRepo| {
        for (name, content) in files {
            repo.write(name, content);
        }
    };
    let project = Project::new(write, file, content);
    let _stop = StopDaemon(&project.home);
    let run = project.nook(&["run", "a prompt", "--wait"]).output();
    run.expect("nook should run");
    project.ended("1")
}

/// `bin/rails` with a directory in place of the database server, in which each database is a
/// directory. The tests of two tasks run at the same time, and those that find rows of others
/// in their database fail.
fn rails(server: &Path) -> String {
    let server = server.display();
    let wait = ["1", "2"].map(|id| wait_until_exists(&format!("'{server}/running-{id}'")));
    let wait = wait.join("\n        ");
    format!(
        r#"#!/bin/sh
test "$RAILS_ENV" = test || exit 64
database='{server}'/"${{DATABASE_URL#postgresql:///}}"
case "$*" in
    'db:create db:test:prepare test:prepare') mkdir -p "$database" ;;
    'db:test:prepare test')
        test -d "$database" || exit 65
        mkdir "$database/rows"
        added=$?
        : > '{server}'/running-"$NOOK_TASK_ID"
        {wait}
        exit "$added" ;;
    *) exit 64 ;;
esac
"#
    )
}

#[test]
fn two_tasks_of_a_rails_project_are_tested_at_the_same_time_each_in_its_own_database() {
    let write = |home: &TempHome, repo: &TestRepo| {
        let server = home.path().join("server");
        std::fs::create_dir(&server).expect("the directory should be created");
        repo.write("Gemfile", "gem \"rails\"\ngem \"rubocop\"\n")
            .write("config/application.rb", "")
            .write(
                "config/database.yml",
                "test:\n  adapter: postgresql\n  database: small_test\n",
            )
            .write("test/add_test.rb", "")
            .write("bin/README", "");
        write_executable(&repo.path().join("bin/rails"), &rails(&server));
    };
    let project = Project::new(write, "app/add.rb", "NAME = \"add\"\n");
    let _stop = StopDaemon(&project.home);
    let started = project.nook(&["status"]).output();
    assert!(started.expect("nook should run").status.success());

    let runs = ["one", "two"].map(|prompt| {
        let mut run = project.nook(&["run", prompt, "--wait"]);
        let run = run.stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        run.expect("nook should run")
    });
    for mut run in runs {
        run.wait().expect("nook should end");
    }

    for id in ["1", "2"] {
        let (state, checks) = project.ended(id);
        assert_eq!(checks, ["rubocop passed", "test passed"], "task {id}");
        assert_eq!(state, "passed", "task {id}");
    }
}

#[test]
fn a_task_of_a_ruby_project_with_a_mistake_fails() {
    let files = [("Gemfile", "gem \"rubocop\"\n")];
    for (content, state, check) in [
        ("NAME = \"add\"\n", "passed", "rubocop passed"),
        ("NAME = 'add'\n", "failed", "rubocop failed"),
    ] {
        let (ended, found) = first_task(&files, "app/add.rb", content);
        assert_eq!(found, [check]);
        assert_eq!(ended, state);
    }
}

#[test]
fn a_task_of_a_python_project_passes_and_one_with_a_mistake_fails() {
    // `old.py` is not formatted, but no task touches it.
    let files = [
        (
            "pyproject.toml",
            "[dependency-groups]\ndev = [\"pytest\", \"ruff\"]\n",
        ),
        ("uv.lock", ""),
        ("old.py", "NAME = 'old'\n"),
        (".gitignore", ".venv\n"),
    ];
    for (line, state, checks) in [
        (
            "return a + b",
            "passed",
            ["lint passed", "fmt passed", "test passed"],
        ),
        (
            "return a + b + len('')",
            "failed",
            ["lint passed", "fmt failed", "test passed"],
        ),
        (
            "return a - b",
            "failed",
            ["lint passed", "fmt passed", "test failed"],
        ),
    ] {
        let content = format!("def add(a, b):\n    {line}\n");
        let (ended, found) = first_task(&files, "add.py", &content);
        assert_eq!(found, checks);
        assert_eq!(ended, state);
    }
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

/// The gate for the format finds the files of the task in `NOOK_DIFF`.
#[test]
fn a_gate_that_nook_init_wrote_judges_the_files_of_the_agent_before_it_ends() {
    let code = |indent: &str| {
        format!("package small\n\nfunc Add(a, b int) int {{\n{indent}return a + b\n}}\n")
    };
    let (right, wrong) = (code("\t"), code("  "));
    let write = |content: &str| bash(&format!("printf '%s' '{content}' > add.go"));
    for (is_new, first, times) in [
        (true, &right, 0),
        (true, &wrong, 1),
        (false, &right, 0),
        (false, &wrong, 1),
    ] {
        let home = TempHome::new();
        let agent = FakeCli::write_to(&home.path().join("agent"), Cli::ClaudeCode);
        agent.will_call(&[write(first)]);
        agent.will_go_on_with(&[&[write(&right)]]);
        let project = Project::with(home, &agent.path(), |_, repo| {
            repo.write("go.mod", "module example.com/small\n");
            // It is not formatted, but no task touches it.
            repo.write("old.go", "package small\n\nfunc Old() {\n  return\n}\n");
            if !is_new {
                repo.write("add.go", "package small\n");
            }
        });
        let _stop = StopDaemon(&project.home);
        let file = project.repo.path().join("nook.toml");
        let written = std::fs::read_to_string(&file).expect("nook init wrote it");
        let during = written.replace("name = \"fmt\"\n", "name = \"fmt\"\nduring = true\n");
        assert_ne!(during, written);
        project.repo.write_nook_toml(&during);
        project.repo.commit("Run a gate before the agent ends");

        let run = project.nook(&["run", "a prompt", "--wait"]).output();
        run.expect("nook should run");

        let told = agent.sent_back();
        assert_eq!(told.len(), times, "new: {is_new}, {told:?}");
        let names_it = |told: &String| told.contains("\n> ./add.go");
        assert!(told.iter().all(names_it), "{told:?}");
        let task = project.details("1");
        let without = task["agent_runs"][0]["gates_during"]["no_result"].as_array();
        assert_eq!(without.map(Vec::len), Some(0), "{task}");
        assert_eq!(task["state"], "passed", "{task}");
    }
}
