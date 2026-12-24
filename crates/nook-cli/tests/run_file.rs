//! Tests of `nook run --file` through the binary and the daemon.

mod common;

use std::fs;
use std::process::{Command, Output, Stdio};

use common::{LONG, StopDaemon, is_alive, pid_in_lock};
use nook_core::event::Event;
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_core::task::TaskState::{self, Passed, Preparing, Queued, Waiting};
use nook_test_support::{
    FakeGitHub, TempHome, Terminal, TerminalOptions, TestRepo, stderr_of, stdout_of, wait_until,
    wait_until_exists, write_executable,
};
use rusqlite::Connection;
use rustix::process::{Signal, kill_process};
use serde_json::{Value, json};

/// Five tasks, of which some come before those that they need.
const FIVE: &str = r#"
[[task]]
name = "ui"
prompt = "Show the reminders"
after = ["api"]

[[task]]
name = "docs"
prompt = "Write the guide"
priority = "low"

[[task]]
name = "api"
prompt = "Use the table in the API"
after = ["table"]
priority = "urgent"

[[task]]
name = "table"
prompt = "Add the table for reminders"

[[task]]
prompt = "Fix the linter"
title = "Lint"
priority = "urgent"
"#;

/// The registered project `app` with one slot. Its agent adds a file, once the file `go` is
/// in the home directory.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let agent = home.path().join("agent.sh");
        write_executable(
            &agent,
            "#!/bin/sh\nset -eu\necho x > \"added-${PWD##*/}\"\n",
        );
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        let go = wait_until_exists(&format!("\"{}/go\"", home.path().display()));
        repo.write_nook_toml(&format!(
            "max_parallel = 1\n[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [worktree]\nsetup = '''{go}'''\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n\
             [pull_request]\nauto = false\n",
            agent.display(),
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    fn go(&self) {
        fs::write(self.home.path().join("go"), "").expect("the file is written");
    }

    /// `nook run --file` with `args`, for a file `plan.toml` with this `text`.
    fn command(&self, text: &str, args: &[&str]) -> Command {
        fs::write(self.home.path().join("plan.toml"), text).expect("the file is written");
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command
            .args(["run", "--file", "../plan.toml"])
            .args(args)
            .env("SHELL", "/bin/sh")
            .current_dir(self.repo.path());
        command
    }

    #[track_caller]
    fn run(&self, text: &str, args: &[&str]) -> Output {
        let output = self.command(text, args).stdin(Stdio::null()).output();
        let output = output.expect("nook should run");
        assert!(output.status.success(), "{output:?}");
        output
    }

    /// The file `text` is refused with `says`, and there is no task.
    #[track_caller]
    fn refuses(&self, text: &str, says: &str) {
        let output = self.command(text, &[]).output().expect("nook should run");
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(
            stderr_of(&output),
            format!("Error: created no task\n{says}")
        );
        assert_eq!(stdout_of(&output), "");
        assert_eq!(self.states(), []);
    }

    fn store(&self) -> EventStore {
        let project = "app".parse().expect("the name is valid");
        EventStore::open(&NookDir::new(self.home.nook_dir()), &project)
            .expect("the store should open")
    }

    fn states(&self) -> Vec<TaskState> {
        let tasks = self.store().tasks().expect("the tasks should be read");
        tasks.into_iter().map(|task| task.state).collect()
    }

    #[track_caller]
    fn wait_until_all_passed(&self, count: usize) {
        wait_until(LONG, || {
            let states = self.states();
            (states == vec![Passed; count]).then_some(()).ok_or(states)
        });
    }

    /// The tasks in the order in which they started, each when the one before had passed.
    fn started(&self) -> Vec<u64> {
        let store = self.store();
        let tasks = store.tasks().expect("the tasks should be read");
        let events = { tasks.iter() }
            .flat_map(|task| store.events(task.id).expect("the events should be read"));
        let mut entered: Vec<_> = events
            .filter_map(|recorded| match recorded.event {
                Event::StateChanged(change) if matches!(change.to, Preparing | Passed) => {
                    Some((recorded.seq, recorded.task.get(), change.to))
                }
                _ => None,
            })
            .collect();
        entered.sort_unstable_by_key(|&(seq, ..)| seq);
        let entered: Vec<_> = { entered.into_iter() }
            .map(|(_, task, state)| (task, state))
            .collect();
        { entered.chunks(2) }
            .map(|pair| {
                let (task, _) = pair[0];
                assert_eq!(pair, [(task, Preparing), (task, Passed)]);
                task
            })
            .collect()
    }

    /// Kills the daemon, so that it can do nothing more.
    fn kill_daemon(&self) {
        let pid = pid_in_lock(&self.home).expect("a daemon should run");
        kill_process(pid, Signal::KILL).expect("the daemon should be killed");
        wait_until(LONG, || (!is_alive(pid)).then_some(()).ok_or("it is alive"));
    }
}

#[test]
fn five_tasks_are_created_together_and_run_in_the_order_that_they_need() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    let output = fixture.run(FIVE, &[]);

    assert_eq!(
        stdout_of(&output),
        "created task 4 \"ui\" on the branch nook/4, which waits for task 3 (waiting)\n\
         queued task 1 \"docs\" on the branch nook/1\n\
         created task 3 \"api\" on the branch nook/3, which waits for task 2 (preparing)\n\
         started task 2 \"table\" on the branch nook/2\n\
         queued task 5 on the branch nook/5\n"
    );
    assert_eq!(stderr_of(&output), "");
    fixture.go();
    fixture.wait_until_all_passed(5);
    // `table` goes first because the urgent `api` needs it.
    assert_eq!(fixture.started(), [2, 3, 5, 4, 1]);
    // Each one starts with the changes of those that it needs.
    let files = fixture.repo.git(&["ls-tree", "--name-only", "nook/4"]);
    for added in ["added-nook-2", "added-nook-3", "added-nook-4"] {
        assert!(files.contains(added), "{files}");
    }
}

#[test]
fn every_mistake_is_named_with_its_line_and_no_task_is_created() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.repo.git(&["branch", "fix/login"]);

    fixture.refuses(
        r#"[[task]]
name = "table"
prompt = "Add the table"
agent = "nobody"

[[task]]
prompt = "Use the table"
after = [
  "table",
  "tabel",
]

[[task]]
prompt = "Fix the login"
branch = "fix/login"
"#,
        "../plan.toml:4: no agent named \"nobody\", only \"fake\", in nook.toml and \
         ~/.nook/nook.toml\n\
         ../plan.toml:10: no task has the name \"tabel\"; one that exists already is named by its \
         number, without quotes\n\
         ../plan.toml:15: the branch \"fix/login\" is already in the repository\n",
    );

    // The daemon has nothing against this one.
    fixture.refuses(
        "[[task]]\nprompt = \"A\"\npriority = \"high\"\n",
        "../plan.toml:3: `priority`: \"high\" is not one of: low, normal, urgent\n",
    );

    // Those that only the file shows come together with those that the daemon finds.
    fixture.refuses(
        r#"[[task]]
name = "a"
prompt = "A"
after = ["c"]
[[task]]
name = "b"
prompt = " "
after = ["a", 7]
priority = "high"
[[task]]
name = "c"
prompt = "C"
after = ["b"]
branch = "x/y"
[[task]]
name = "c"
after = ["c"]
branch = "x-y"
[[task]]
prompt = "X"
branch = "X"
"#,
        "../plan.toml:4: the tasks would wait for each other in a circle: \"a\" needs \"c\" needs \
         \"b\" needs \"a\"\n\
         ../plan.toml:7: the prompt is empty\n\
         ../plan.toml:8: no task 7\n\
         ../plan.toml:9: `priority`: \"high\" is not one of: low, normal, urgent\n\
         ../plan.toml:15: the task needs a `prompt` or an `issue`\n\
         ../plan.toml:16: another task has the name \"c\" already\n\
         ../plan.toml:18: the branch \"x-y\" cannot be next to \"x/y\", which is already used by \
         another task of the list\n\
         ../plan.toml:21: the branch \"X\" cannot be next to \"x/y\", which is already used by \
         another task of the list\n",
    );
}

#[test]
fn a_branch_of_an_open_task_is_taken() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    // The first one waits for `go`, so the second one waits for the only slot and has no
    // branch in the repository yet.
    let two = "[[task]]\nprompt = \"A\"\n[[task]]\nprompt = \"B\"\nbranch = \"login\"\n";
    fixture.run(two, &[]);

    let again = "[[task]]\nprompt = \"C\"\nbranch = \"login\"\n";
    let output = fixture.command(again, &[]).output();

    assert_eq!(
        stderr_of(&output.expect("nook should run")),
        "Error: created no task\n\
         ../plan.toml:3: the branch \"login\" is already used by task 2\n"
    );
    assert_eq!(fixture.states().len(), 2);
}

#[test]
fn an_issue_gives_the_prompt_and_the_branch_and_one_that_cannot_be_read_is_a_mistake() {
    let fixture = Fixture::new();
    let github = FakeGitHub::new(fixture.home.path());
    fixture
        .repo
        .git(&["remote", "add", "origin", FakeGitHub::URL]);
    let _stop = StopDaemon(&fixture.home);
    github.set_issues(&[(52, "Limit the login", "Three tries.", &[])]);
    github.close_issue(52);

    fixture.refuses(
        "[[task]]\nissue = 52\n[[task]]\nprompt = \"a\"\nissue = 53\n",
        "../plan.toml:5: GitHub has no issue #53 in yournook/app that your login can see; \
         `gh auth status` shows the login\n",
    );

    let output = fixture.run("[[task]]\nissue = 52\nprompt = \"Keep it short.\"\n", &[]);

    assert_eq!(stderr_of(&output), "warning: issue #52 is closed\n");
    assert_eq!(
        stdout_of(&output),
        "started task 1 on the branch limit-the-login\n"
    );
    let task = fixture.store().tasks().unwrap().remove(0);
    let prompt = task.prompt.as_deref().unwrap();
    assert!(prompt.contains("Three tries."), "{prompt}");
    assert!(prompt.ends_with("Keep it short."), "{prompt}");
    assert_eq!(task.issue.map(|issue| issue.number), Some(52));
}

#[test]
fn in_a_terminal_the_list_is_shown_and_nothing_is_created_before_the_answer() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let ask = || {
        let size = TerminalOptions::default().size(40, 132);
        let terminal = Terminal::spawn(fixture.command(FIVE, &[]), &size);
        terminal.wait_for_text(LONG, "Create 5 tasks? [Y/n]");
        terminal
    };

    let mut terminal = ask();
    assert_eq!(
        terminal.screen_text(),
        "\
order  name   priority  waits for  title
1      table  normal    -          Add the table for reminders
2      api    urgent    table      Use the table in the API
3      -      urgent    -          Lint
4      ui     normal    api        Show the reminders
5      docs   low       -          Write the guide
Create 5 tasks? [Y/n]"
    );
    terminal.send(b"maybe\rn\r");
    assert!(terminal.wait_for_exit(LONG).success());
    terminal.wait_for_text(LONG, "created no task");
    assert_eq!(fixture.states(), []);

    let mut terminal = ask();
    terminal.send(b"\r");
    assert!(terminal.wait_for_exit(LONG).success());
    terminal.wait_for_text(LONG, "started task 2 \"table\" on the branch nook/2");
    let states = fixture.states();
    assert_eq!(states[2..], [Waiting, Waiting, Queued]);

    // One that exists already has no name in the file.
    let behind = "[[task]]\nprompt = \"Last\"\nafter = [4]\n";
    let size = TerminalOptions::default().size(40, 132);
    let mut terminal = Terminal::spawn(fixture.command(behind, &[]), &size);
    terminal.wait_for_text(LONG, "Create 1 task? [Y/n]");
    let text = terminal.screen_text();
    assert!(text.contains("normal    task 4 (waiting)  Last"), "{text}");
    terminal.send(b"n\r");
    assert!(terminal.wait_for_exit(LONG).success());

    // With the option, there is no question that would wait for an answer.
    let one = "[[task]]\nprompt = \"More\"\n";
    let size = TerminalOptions::default();
    let mut terminal = Terminal::spawn(fixture.command(one, &["--yes"]), &size);
    assert!(terminal.wait_for_exit(LONG).success());
    terminal.wait_for_text(LONG, "queued task 6 on the branch nook/6");
    assert!(!terminal.screen_text().contains("Create"));
}

#[test]
fn as_json_each_task_has_its_name_and_number_and_can_need_one_that_exists() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.run("[[task]]\nprompt = \"The first\"\n", &[]);

    let plan = "[[task]]\nname = \"last\"\nprompt = \"C\"\nafter = [\"mid\", 1]\n\
                [[task]]\nname = \"mid\"\nprompt = \"B\"\nbranch = \"mid\"\nafter = [1]\n\
                [[task]]\nprompt = \"A\"\nscope = [\"docs/**\"]\n";
    let output = fixture.run(plan, &["--json"]);

    let json: Value = serde_json::from_slice(&output.stdout).expect("the output is JSON");
    assert_eq!(json["version"], 2);
    assert_eq!(json["project"], "app");
    let tasks = json["tasks"].as_array().expect("it has a list of tasks");
    let short: Vec<Value> = { tasks.iter() }
        .map(|task| {
            json!([
                task["name"],
                task["id"],
                task["branch"],
                task["state"],
                task["title"]
            ])
        })
        .collect();
    assert_eq!(
        short,
        [
            json!(["last", 3, "nook/3", "waiting", "C"]),
            json!(["mid", 2, "mid", "waiting", "B"]),
            json!([null, 4, "nook/4", "queued", "A"]),
        ]
    );
    let held: Vec<_> = { tasks[0]["held_back_by"].as_array().unwrap().iter() }
        .map(|holder| holder["task"].clone())
        .collect();
    assert_eq!(held, [1, 2]);
    let id = "4".parse().expect("it is an ID");
    let events = fixture.store().events(id).expect("the events are read");
    let Event::TaskCreated(created) = &events[0].event else {
        panic!("{events:?}");
    };
    assert_eq!(created.agent.as_deref(), Some("fake"));
    let scope: Vec<_> = created.scope.iter().map(ToString::to_string).collect();
    assert_eq!(scope, ["docs/**"]);
}

#[test]
fn a_daemon_that_is_killed_while_it_creates_the_tasks_leaves_none_and_one_after_it_all() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let daemon = |args: &[&str]| {
        let mut command = fixture.home.command(env!("CARGO_BIN_EXE_nook"));
        let output = command.args(args).current_dir(fixture.repo.path()).output();
        assert!(
            output.expect("nook should run").status.success(),
            "{args:?}"
        );
    };
    daemon(&["status"]);
    assert_eq!(fixture.states(), []);
    let nook = NookDir::new(fixture.home.nook_dir());
    let database = Connection::open(nook.database(&"app".parse().unwrap())).unwrap();
    // The daemon never gets past the fourth task.
    database
        .execute_batch(
            "CREATE VIEW endless AS
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n)
                 SELECT count(*) AS total FROM n;
             CREATE TRIGGER hangs BEFORE INSERT ON events WHEN NEW.task_id = 4
                 BEGIN SELECT total FROM endless; END;",
        )
        .unwrap();
    database.busy_timeout(std::time::Duration::ZERO).unwrap();

    let mut command = fixture.command(FIVE, &["--yes"]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut creates = command.spawn().expect("nook should run");
    // Nothing else writes, so it is creating the tasks once the database is locked.
    wait_until(LONG, || {
        match database.execute_batch("BEGIN IMMEDIATE; ROLLBACK;") {
            Err(_) => Ok(()),
            Ok(()) => Err("the daemon does not write"),
        }
    });
    fixture.kill_daemon();
    assert!(!creates.wait().expect("nook should end").success());

    assert_eq!(fixture.states(), []);
    database
        .execute_batch("DROP TRIGGER hangs; DROP VIEW endless;")
        .unwrap();
    fixture.run(FIVE, &[]);
    fixture.kill_daemon();
    assert_eq!(fixture.states().len(), 5);

    // The next daemon goes on with the queue.
    fixture.go();
    daemon(&["daemon", "start"]);
    wait_until(LONG, || {
        let states = fixture.states();
        (states[0] == Passed && states[4] == Passed)
            .then_some(())
            .ok_or(states)
    });
}

#[test]
fn a_file_that_cannot_be_used_and_options_that_do_not_fit_are_refused() {
    let fixture = Fixture::new();
    let nook = |args: &[&str]| {
        let mut command = fixture.home.command(env!("CARGO_BIN_EXE_nook"));
        let output = command.args(args).current_dir(fixture.repo.path()).output();
        let output = output.expect("nook should run");
        (output.status.code(), stderr_of(&output))
    };
    let (code, said) = nook(&["run", "--file", "missing.toml"]);
    assert_eq!(code, Some(1));
    assert!(
        said.starts_with("Error: could not read missing.toml"),
        "{said}"
    );
    let output = fixture.command("# nothing\n", &[]).output().unwrap();
    assert_eq!(stderr_of(&output), "Error: ../plan.toml has no [[task]]\n");
    let output = fixture.command("task = 1\n", &[]).output().unwrap();
    let says = "Error: created no task\n\
                ../plan.toml:1: write [[task]] with two brackets on each side\n";
    assert_eq!(stderr_of(&output), says);

    for args in [
        &["--file", "plan.toml", "a prompt"][..],
        &["--file", "plan.toml", "--wait"],
        &["--file", "plan.toml", "--priority", "low"],
        &["--yes", "a prompt"],
        &["--json", "a prompt"],
    ] {
        let (code, said) = nook(&[&["run"], args].concat());
        assert_eq!(code, Some(2), "{args:?}: {said}");
    }
}

/// Runs `example`, which has the tasks `table` and `api`.
#[track_caller]
fn runs(example: &str) {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let output = fixture.run(example, &[]);
    assert_eq!(
        stdout_of(&output),
        "started task 1 \"table\" on the branch nook/1\n\
         created task 2 \"api\" on the branch nook/2, which waits for task 1 (preparing)\n"
    );
}

#[test]
fn the_example_in_the_help_runs() {
    let home = TempHome::new();
    let mut command = home.command(env!("CARGO_BIN_EXE_nook"));
    let help = command.args(["run", "--help"]).output();
    let help = stdout_of(&help.expect("nook should run"));
    let (_, example) = help.split_once("A file for --file:\n").expect("it has one");
    let (example, _) = example.split_once("\nExit codes:").expect("it ends");
    runs(example);
}

#[test]
fn the_example_in_the_documentation_runs() {
    let page = include_str!("../../../docs/task-files.md");
    let examples: Vec<_> = page.split("```toml\n").skip(1).collect();
    assert_eq!(examples.len(), 1, "a test has to run each example");
    let (example, _) = examples[0].split_once("```").expect("it ends");
    runs(example);
}
