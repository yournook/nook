//! Tests of `nook run --file` through the binary and the daemon.

mod common;

use std::fs;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::LONG;
use common::project::{FAKE, Project};
use nook_core::records::prompt::LONGEST_TEXT;
use nook_core::records::store::EventStore;
use nook_core::records::task::TaskState::{Passed, Preparing, Queued, Waiting};
use nook_protocol::event::{Event, RecordedEvent};
use nook_test_support::{
    FakeGitHub, TempHome, Terminal, TerminalOptions, stderr_of, stdout_of, wait_until,
    wait_until_exists, write_executable,
};
use rusqlite::Connection;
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

impl Project {
    fn new() -> Self {
        let home = TempHome::new();
        write_executable(
            &home.path().join("agent.sh"),
            "#!/bin/sh\nset -eu\necho x > \"added-${PWD##*/}\"\n",
        );
        let go = wait_until_exists("\"{home}/go\"");
        let settings = format!(
            "max_parallel = 1
{FAKE}[worktree]
setup = '''{go}'''
\
             [[gate]]
name = \"test\"
command = \"true\"
\
             [pull_request]
auto = false
"
        );
        Self::create(home, &[], &settings)
    }

    /// `nook run --file` with `args`, for a file `plan.toml` with this `text`.
    fn with_file(&self, text: &str, args: &[&str]) -> Command {
        self.put("plan.toml", text);
        self.command(&[&["run", "--file", "../plan.toml"], args].concat())
    }

    #[track_caller]
    fn run(&self, text: &str, args: &[&str]) -> Output {
        self.put("plan.toml", text);
        self.nook(&[&["run", "--file", "../plan.toml"], args].concat(), 0)
    }

    /// The file `text` is refused with `says`, and there is no task.
    #[track_caller]
    fn refuses(&self, text: &str, says: &str) {
        self.put("plan.toml", text);
        let why = self.refused(&["run", "--file", "../plan.toml"]);
        assert_eq!(why, format!("Error: created no task\n{says}"));
        assert_eq!(self.states(), []);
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
}

#[test]
fn five_tasks_are_created_together_and_run_in_the_order_that_they_need() {
    let fixture = Project::new();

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
    fixture.put("go", "");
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
    let fixture = Project::new();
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
    let fixture = Project::new();
    // The first one waits for `go`, so the second one waits for the only slot and has no
    // branch in the repository yet.
    let two = "[[task]]\nprompt = \"A\"\n[[task]]\nprompt = \"B\"\nbranch = \"login\"\n";
    fixture.run(two, &[]);

    let again = "[[task]]\nprompt = \"C\"\nbranch = \"login\"\n";
    let output = fixture.with_file(again, &[]).output();

    assert_eq!(
        stderr_of(&output.expect("nook should run")),
        "Error: created no task\n\
         ../plan.toml:3: the branch \"login\" is already used by task 2\n"
    );
    assert_eq!(fixture.states().len(), 2);
}

#[test]
fn an_issue_gives_the_prompt_and_the_branch_and_one_that_cannot_be_read_is_a_mistake() {
    let fixture = Project::new();
    let github = FakeGitHub::new(fixture.home.path());
    fixture
        .repo
        .git(&["remote", "add", "origin", FakeGitHub::URL]);
    github.set_issues(&[(52, "Limit the login", "Three tries.", &[])]);
    github.close_issue(52);

    fixture.refuses(
        "[[task]]\nissue = 52\n[[task]]\nprompt = \"a\"\nissue = 53\n",
        "../plan.toml:5: GitHub has no issue #53 in yournook/app that your login can see; \
         `gh auth status` shows the login\n",
    );

    let plan = "[[task]]\nissue = 52\nprompt = \"Keep it short.\"\n";
    fixture.put("plan.toml", plan);
    let (says, warns) = fixture.warns(&["run", "--file", "../plan.toml"]);

    assert_eq!(warns, "warning: issue #52 is closed\n");
    assert_eq!(says, "started task 1 on the branch limit-the-login\n");
    let task = fixture.store().tasks().unwrap().remove(0);
    let prompt = task.prompt.as_deref().unwrap();
    assert!(prompt.contains("Three tries."), "{prompt}");
    assert!(prompt.ends_with("Keep it short."), "{prompt}");
    assert_eq!(task.issue.map(|issue| issue.number), Some(52));
}

#[test]
fn an_issue_that_is_too_long_for_an_agent_is_a_mistake_also_together_with_the_prompt() {
    let fixture = Project::new();
    let github = FakeGitHub::new(fixture.home.path());
    fixture
        .repo
        .git(&["remote", "add", "origin", FakeGitHub::URL]);
    let longest = LONGEST_TEXT - "Fix it\n\n".len();
    let bodies = [longest, longest + 1].map(|len| "x".repeat(len));
    github.set_issues(&[
        (52, "Fix it", &bodies[0], &[]),
        (53, "Fix it", &bodies[1], &[]),
    ]);
    let why = "the text is too long: it has 121 KiB, and an agent can get 120 KiB; put it in a \
               file of the repository and name that";
    fixture.refuses(
        "[[task]]\nprompt = \"a\"\n[[task]]\nissue = 53\n[[task]]\nprompt = \"b\"\nissue = 52\n",
        &format!("../plan.toml:4: {why}\n../plan.toml:6: {why}\n"),
    );

    let output = fixture.run("[[task]]\nissue = 52\n", &[]);
    assert!(output.status.success(), "{}", stderr_of(&output));
}

#[test]
fn in_a_terminal_the_list_is_shown_and_nothing_is_created_before_the_answer() {
    let fixture = Project::new();
    let ask = || {
        let size = TerminalOptions::default().size(40, 132);
        let terminal = Terminal::spawn(fixture.with_file(FIVE, &[]), &size);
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
    let mut terminal = Terminal::spawn(fixture.with_file(behind, &[]), &size);
    terminal.wait_for_text(LONG, "Create 1 task? [Y/n]");
    let text = terminal.screen_text();
    assert!(text.contains("normal    task 4 (waiting)  Last"), "{text}");
    terminal.send(b"n\r");
    assert!(terminal.wait_for_exit(LONG).success());

    // With the option, there is no question that would wait for an answer.
    let one = "[[task]]\nprompt = \"More\"\n";
    let size = TerminalOptions::default();
    let mut terminal = Terminal::spawn(fixture.with_file(one, &["--yes"]), &size);
    assert!(terminal.wait_for_exit(LONG).success());
    terminal.wait_for_text(LONG, "queued task 6 on the branch nook/6");
    assert!(!terminal.screen_text().contains("Create"));
}

/// Protects `docs/task-files.md#json`.
#[test]
fn as_json_each_task_has_its_name_and_number_and_can_need_one_that_exists() {
    let fixture = Project::new();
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
    let fixture = Project::new();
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
    let nook = fixture.nook_dir();
    let project = "app".parse().unwrap();
    drop(EventStore::create(&nook, &project).unwrap());
    let database = Connection::open(nook.database(&project)).unwrap();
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

    let mut command = fixture.with_file(FIVE, &["--yes"]);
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
    fixture.put("go", "");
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
    let fixture = Project::new();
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
    let output = fixture.with_file("# nothing\n", &[]).output().unwrap();
    assert_eq!(stderr_of(&output), "Error: ../plan.toml has no [[task]]\n");
    let output = fixture.with_file("task = 1\n", &[]).output().unwrap();
    let says = "Error: created no task\n\
                ../plan.toml:1: write [[task]] with two brackets on each side\n";
    assert_eq!(stderr_of(&output), says);

    for args in [
        &["--file", "plan.toml", "a prompt"][..],
        &["--file", "plan.toml", "--wait"],
        &["--file", "plan.toml", "--priority", "low"],
        &["--yes", "a prompt"],
        &["--json", "a prompt"],
        &["--again", "a prompt"],
    ] {
        let (code, said) = nook(&[&["run"], args].concat());
        assert_eq!(code, Some(2), "{args:?}: {said}");
    }
}

/// A file in the repository. The task `table` starts at once, and the others wait.
const PLAN: &str = r#"[[task]]
name = "table"
prompt = "Add the table"

[[task]]
name = "api"
prompt = """
Use the table
in the API"""
after = ["table"]

[[task]]
name = "ui"
prompt = "Show it"
"#;

/// The same after a person has changed it. Each task is different.
const CHANGED: &str = r#"[[task]]
name = "table"
prompt = "Add no table"

[[task]]
name = "api"
prompt = """
Use the table
in the CLI"""
priority = "urgent"

[[task]]
name = "docs"
prompt = "Write the guide"
"#;

/// What is different between the two.
const DIFFERENCE: &str = r#"keeps task 1 "table" as it is, because it has started: Add the table
  prompt: Add the table -> Add no table
changes task 2 "api": Use the table
  prompt:
    - in the API
    + in the CLI
  after: "table" -> -
  priority: normal -> urgent
creates a task "docs": Write the guide
drops task 3 "ui", which is not in the file anymore: Show it
"#;

/// What is said once it is applied.
const APPLIED: &str = r#"queued task 4 "docs" on the branch nook/4
changed task 2, which is queued
dropped task 3, which was waiting
"#;

impl Project {
    /// `nook run --file plan.toml` with `args`, for a file in the repository with this `text`.
    fn given(&self, text: &str, args: &[&str]) -> Command {
        fs::write(self.repo.path().join("plan.toml"), text).expect("the file is written");
        self.command(&[&["run", "--file", "plan.toml"], args].concat())
    }

    /// With [`PLAN`]. The task 1 has started.
    fn with_plan() -> Self {
        let fixture = Self::new();
        let (code, _, stderr) = ends(fixture.given(PLAN, &[]));
        assert_eq!(code, 0, "{stderr}");
        fixture
    }

    /// All events of the tasks that wait. The first one runs, so it has new ones at any time.
    fn recorded(&self) -> Vec<RecordedEvent> {
        let store = self.store();
        let tasks = store.tasks().expect("the tasks should be read");
        let waiting = tasks.iter().skip(1);
        waiting
            .flat_map(|task| store.events(task.id).expect("the events should be read"))
            .collect()
    }
}

/// The exit code of `command` without a terminal, and what it printed.
fn ends(mut command: Command) -> (i32, String, String) {
    let output = command.stdin(Stdio::null()).output();
    let output = output.expect("nook should run");
    let code = output.status.code().expect("it exits");
    (code, stdout_of(&output), stderr_of(&output))
}

#[test]
fn a_file_that_was_given_before_changes_the_tasks_only_after_a_yes() {
    let fixture = Project::with_plan();
    let before = fixture.recorded();

    // There is nobody to ask.
    let (code, stdout, stderr) = ends(fixture.given(CHANGED, &[]));
    assert_eq!((code, stdout.as_str()), (1, DIFFERENCE));
    assert_eq!(
        stderr,
        "Error: changed nothing: this creates 1 task and changes 1 task and drops 1 task, so \
         without a terminal it needs `--yes`\n"
    );
    assert_eq!(fixture.recorded(), before);

    let (code, stdout, stderr) = ends(fixture.given(CHANGED, &["--yes"]));
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert_eq!(stdout, format!("{DIFFERENCE}{APPLIED}"));

    // Only the one that has started is different now.
    let before = fixture.recorded();
    let (code, stdout, stderr) = ends(fixture.given(CHANGED, &[]));
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert_eq!(
        stdout,
        "keeps task 1 \"table\" as it is, because it has started: Add the table\n\
         \x20 prompt: Add the table -> Add no table\n\
         changed nothing: nothing else is different; `--again` creates all of its tasks once more\n"
    );
    assert_eq!(fixture.recorded(), before);
}

#[test]
fn an_unchanged_file_creates_nothing_a_second_time_unless_the_user_wants_that() {
    let fixture = Project::with_plan();
    for args in [&[][..], &["--yes"]] {
        let (code, stdout, stderr) = ends(fixture.given(PLAN, args));
        assert_eq!((code, stderr.as_str()), (0, ""));
        assert_eq!(
            stdout,
            "changed nothing: plan.toml was given before and has not changed; `--again` creates \
             all of its tasks once more\n"
        );
    }
    assert_eq!(fixture.states().len(), 3);

    let (code, stdout, _) = ends(fixture.given(PLAN, &["--again"]));
    assert_eq!(code, 0);
    assert!(stdout.contains("queued task 4 \"table\""), "{stdout}");
    assert_eq!(fixture.states().len(), 6);

    let (code, stdout, _) = ends(fixture.given("[[task]]\nname = \"api\"\nprompt = \"A\"\n", &[]));
    assert_eq!(code, 1);
    assert!(stdout.contains("drops task 4 \"table\""), "{stdout}");
    assert!(!stdout.contains("task 1"), "{stdout}");
}

#[test]
fn a_file_is_known_by_its_place_in_the_repository_however_it_is_written() {
    let fixture = Project::with_plan();
    let repo = fixture.repo.path();
    let is_known = |dir: &std::path::Path, path: &str| {
        let mut command = fixture.command(&["run", "--file", path]);
        let (code, stdout, stderr) = ends({
            command.current_dir(dir);
            command
        });
        assert_eq!(code, 0, "{path}: {stderr}");
        stdout.contains("was given before and has not changed")
    };
    let sub = repo.join("docs");
    fs::create_dir(&sub).unwrap();
    assert!(is_known(&sub, "../plan.toml"));
    assert!(is_known(repo, repo.join("plan.toml").to_str().unwrap()));
    let link = fixture.path("link");
    std::os::unix::fs::symlink(repo, &link).unwrap();
    assert!(is_known(&sub, link.join("plan.toml").to_str().unwrap()));
    // Another worktree of the project has the same file.
    let tree = fixture.path("tree");
    fixture
        .repo
        .git(&["worktree", "add", "--detach", tree.to_str().unwrap()]);
    fs::write(tree.join("plan.toml"), PLAN).unwrap();
    assert!(is_known(&tree, "plan.toml"));
    // It is that also if it is named from somewhere else, and inside of the first worktree.
    assert!(is_known(repo, tree.join("plan.toml").to_str().unwrap()));
    fixture
        .repo
        .git(&["worktree", "add", "--detach", "trees/inner"]);
    fs::write(repo.join("trees/inner/plan.toml"), PLAN).unwrap();
    assert!(is_known(repo, "trees/inner/plan.toml"));
    // Another repository in there is none of its worktrees, so its files are only files in it.
    fixture.repo.git(&["init", "-q", "other"]);
    fs::write(repo.join("other/plan.toml"), PLAN).unwrap();
    assert!(!is_known(repo, "other/plan.toml"));
    assert!(is_known(repo, "other/plan.toml"));
    // The file system of a Mac finds it with other letters too.
    if repo.join("PLAN.toml").exists() {
        assert!(is_known(repo, "PLAN.toml"));
    }
    // A link in its place is the same file, wherever it leads.
    let moved = fixture.path("moved.toml");
    fs::rename(repo.join("plan.toml"), &moved).unwrap();
    std::os::unix::fs::symlink(&moved, repo.join("plan.toml")).unwrap();
    assert!(is_known(repo, "plan.toml"));

    // The same text at another place is another file, and one outside is never known again.
    fs::write(sub.join("plan.toml"), PLAN).unwrap();
    assert!(!is_known(repo, "docs/plan.toml"));
    assert!(is_known(&sub, "plan.toml"));
    let count = fixture.states().len();
    fs::write(fixture.path("plan.toml"), PLAN).unwrap();
    assert!(!is_known(repo, "../plan.toml"));
    assert!(!is_known(repo, "../plan.toml"));
    assert_eq!(fixture.states().len(), count + 6);
}

#[test]
fn a_folder_that_git_cannot_use_is_no_repository_of_the_file() {
    let fixture = Project::with_plan();
    let repo = fixture.repo.path();
    let is_known = |file: &std::path::Path| {
        fs::write(file, PLAN).unwrap();
        let path = file.to_str().unwrap();
        let (code, stdout, stderr) = ends(fixture.command(&["run", "--file", path]));
        assert_eq!((code, stderr.as_str()), (0, ""), "{path}");
        stdout.contains("was given before and has not changed")
    };
    // Dotfiles can be in a bare one. Git passes over an empty one, and refuses the others.
    for kind in ["bare", "empty", "lost"] {
        let [outside, inside] = [fixture.home.path(), repo].map(|dir| dir.join(kind));
        for dir in [&outside, &inside] {
            fs::create_dir(dir).unwrap();
            let git = dir.join(".git");
            match kind {
                "bare" => {
                    let init = ["init", "-q", "--bare", git.to_str().unwrap()];
                    fixture.repo.git(&init);
                }
                "empty" => fs::create_dir(git).unwrap(),
                _ => fs::write(git, "gitdir: /nowhere\n").unwrap(),
            }
        }
        let sub = outside.join("plans");
        fs::create_dir(&sub).unwrap();
        for file in [outside.join("plan.toml"), sub.join("plan.toml")] {
            assert!(!is_known(&file), "{kind}");
            assert!(!is_known(&file), "{kind}");
        }
        // This one is in the repository of the project, at a place of its own.
        let file = inside.join("plan.toml");
        assert!(!is_known(&file), "{kind}");
        assert!(is_known(&file), "{kind}");
    }
}

#[test]
fn a_file_in_a_worktree_that_git_refuses_because_of_its_owner_is_known() {
    let fixture = Project::with_plan();
    let repo = fixture.repo.path().canonicalize().unwrap();
    let tree = fixture.path("tree");
    fixture
        .repo
        .git(&["worktree", "add", "--detach", tree.to_str().unwrap()]);
    fs::write(tree.join("plan.toml"), PLAN).unwrap();
    // As if both were of another user, and only the first one were trusted.
    let distrust = |command: &mut Command| {
        command
            .env("GIT_TEST_ASSUME_DIFFERENT_OWNER", "1")
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "safe.directory")
            .env("GIT_CONFIG_VALUE_0", &repo);
    };
    let mut git = fixture.home.command("git");
    git.args(["rev-parse", "--git-dir"]).current_dir(&tree);
    distrust(&mut git);
    let (code, _, stderr) = ends(git);
    assert_eq!(code, 128);
    assert!(stderr.contains("dubious ownership"), "{stderr}");

    let mut nook = fixture.command(&["run", "--file", "../tree/plan.toml"]);
    distrust(&mut nook);
    let (code, stdout, stderr) = ends(nook);
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert!(stdout.contains("was given before and has not changed"));
    assert_eq!(fixture.states().len(), 3);
}

#[test]
fn nothing_is_created_twice_because_git_could_not_say_where_the_file_is() {
    let fixture = Project::with_plan();
    let refuses = |command: Command, why: &str| {
        let (code, stdout, stderr) = ends(command);
        assert_eq!((code, stdout.as_str()), (1, ""));
        assert!(stderr.contains("was given before"), "{stderr}");
        assert!(stderr.contains("use `--again`"), "{stderr}");
        assert!(stderr.contains(why), "{stderr}");
        assert_eq!(fixture.states().len(), 3);
    };
    let mut command = fixture.given(PLAN, &["--yes"]);
    // The daemon still has the Git that it started with.
    command.env("PATH", fixture.home.path());
    refuses(command, "git");

    let tree = fixture.path("tree");
    fixture
        .repo
        .git(&["worktree", "add", "--detach", tree.to_str().unwrap()]);
    fs::write(tree.join("plan.toml"), PLAN).unwrap();
    // As if the repository had been moved.
    fs::write(tree.join(".git"), "gitdir: /nowhere/.git/worktrees/tree\n").unwrap();
    let file = ["run", "--file", "../tree/plan.toml"];
    refuses(fixture.command(&file), "run `git worktree repair`");

    // Who wants new ones can have them.
    let again = [&file[..], &["--again"]].concat();
    let (code, _, stderr) = ends(fixture.command(&again));
    assert_eq!(code, 0);
    let warning = "warning: Nook will not know ../tree/plan.toml again: Git lists ";
    assert!(stderr.starts_with(warning), "{stderr}");
    assert_eq!(fixture.states().len(), 6);
}

#[test]
fn a_file_is_known_also_while_a_worktree_is_half_made() {
    let fixture = Project::new();
    // So nothing but this test changes the worktrees.
    let (code, _, stderr) = ends(fixture.command(&["project", "stop"]));
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = ends(fixture.given(PLAN, &[]));
    assert_eq!(code, 0, "{stderr}");
    let tree = fixture.path("tree");
    fixture
        .repo
        .git(&["worktree", "add", "--detach", tree.to_str().unwrap()]);
    let half_made = fixture.repo.path().join(".git/worktrees/tree/commondir");
    let whole = fs::read(&half_made).unwrap();

    // This Git counts how often it lists the worktrees. After the first time, what is half made
    // becomes whole if `next` is there.
    let bin = fixture.path("bin");
    fs::create_dir(&bin).unwrap();
    let [lists, next] = ["lists", "next"].map(|name| bin.join(name));
    let git = format!(
        "#!/bin/sh\nPATH=/usr/bin:/bin\nexport PATH\ngit \"$@\"\ncode=$?\n\
         case \" $* \" in *\" worktree list \"*)\n\
         echo x >> '{}'\n[ ! -e '{next}' ] || mv '{next}' '{}' ;;\nesac\nexit $code\n",
        lists.display(),
        half_made.display(),
        next = next.display(),
    );
    write_executable(&bin.join("git"), &git);
    let given = || {
        let mut command = fixture.command(&["run", "--file", "plan.toml"]);
        command.env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
        let ended = ends(command);
        assert_eq!(fixture.states().len(), 3);
        let count = fs::read_to_string(&lists).unwrap().lines().count();
        fs::remove_file(&lists).unwrap();
        (ended, count)
    };

    fs::write(&half_made, "").unwrap();
    fs::write(&next, whole).unwrap();
    let ((code, stdout, stderr), count) = given();
    assert_eq!((code, stderr.as_str()), (0, ""));
    let says = "was given before and has not changed";
    assert!(stdout.contains(says), "{stdout}");
    assert_eq!(count, 2);

    // If it stays half made, Nook gives up and names both ways to go on.
    fs::write(&half_made, "").unwrap();
    let start = Instant::now();
    let ((code, stdout, stderr), count) = given();
    // The pauses alone take a second, however fast Git is.
    assert!(start.elapsed() >= Duration::from_secs(1));
    assert_eq!((code, stdout.as_str()), (1, ""));
    let says = "Error: created no task, because Nook cannot tell whether plan.toml was given \
                before; if a task is just starting or being removed, try again in a moment, and if \
                not, use `--again` to create all of its tasks as new ones: git ";
    assert!(stderr.starts_with(says), "{stderr}");
    assert_eq!(count, 21);
}

#[test]
fn a_mistake_in_a_file_that_was_given_before_changes_nothing() {
    let fixture = Project::with_plan();
    let before = fixture.recorded();
    // One that the daemon finds, one that only the file shows, and both.
    for (wrong, mistakes) in [
        (("Write the guide", " "), &["14: the prompt is empty"][..]),
        (
            ("\"urgent\"", "\"high\""),
            &["10: `priority`: \"high\" is not one of: low, normal, urgent"],
        ),
        (
            ("priority = \"urgent\"", "after = [77]\npriority = 1"),
            &[
                "10: no task 77",
                "11: `priority`: it has to be a text in quotes",
            ],
        ),
    ] {
        let text = CHANGED.replace(wrong.0, wrong.1);
        for args in [&[][..], &["--yes"]] {
            let (code, stdout, stderr) = ends(fixture.given(&text, args));
            assert_eq!((code, stdout.as_str()), (1, ""));
            let lines = mistakes.iter().map(|it| format!("plan.toml:{it}\n"));
            let lines: String = lines.collect();
            assert_eq!(stderr, format!("Error: changed nothing\n{lines}"));
        }
    }
    assert_eq!(fixture.recorded(), before);
}

#[test]
fn in_a_terminal_the_difference_is_asked_about_once_and_shown_anew_if_a_task_started() {
    let fixture = Project::with_plan();
    let before = fixture.recorded();
    let size = TerminalOptions::default().size(60, 100);
    let ask = |text: &str, question: &str| {
        let terminal = Terminal::spawn(fixture.given(text, &[]), &size);
        terminal.wait_for_text(LONG, question);
        terminal
    };

    // Only enter drops nothing.
    let question = "This creates 1 task and changes 1 task and drops 1 task. Go on? [y/N]";
    let mut terminal = ask(CHANGED, question);
    assert!(terminal.screen_text().starts_with(DIFFERENCE));
    terminal.send(b"\r");
    assert!(terminal.wait_for_exit(LONG).success());
    terminal.wait_for_text(LONG, "changed nothing");
    assert_eq!(fixture.recorded(), before);

    // The task 1 passes while the question is open, so the others start.
    let less = PLAN.replace("Show it", "Show less");
    let mut terminal = ask(&less, "This changes 1 task. Go on? [Y/n]");
    fixture.put("go", "");
    fixture.wait_until_all_passed(3);
    terminal.send(b"\r");
    assert!(terminal.wait_for_exit(LONG).success());
    terminal.wait_for_text(
        LONG,
        "changed nothing: the difference is another one by now",
    );
    terminal.wait_for_text(
        LONG,
        "keeps task 3 \"ui\" as it is, because it has started: Show it",
    );
    let prompt = fixture.store().tasks().unwrap().remove(2).prompt;
    assert_eq!(prompt.as_deref(), Some("Show it"));

    // Only enter creates a task, and there is no second question.
    let more = format!("{PLAN}[[task]]\nprompt = \"More\"\n");
    let mut terminal = ask(&more, "This creates 1 task. Go on? [Y/n]");
    terminal.send(b"\r");
    assert!(terminal.wait_for_exit(LONG).success());
    terminal.wait_for_text(LONG, "started task 4 on the branch nook/4");
}

#[test]
fn as_json_the_difference_says_whether_it_was_applied() {
    let fixture = Project::with_plan();
    let json = |text: &str, args: &[&str]| -> (i32, Value, String) {
        let (code, stdout, stderr) = ends(fixture.given(text, args));
        let json = serde_json::from_str(&stdout).expect("the output is JSON");
        (code, json, stderr)
    };
    let short = |json: &Value| -> Vec<Value> {
        let steps = json["difference"].as_array().expect("it has a list");
        let short = |step: &Value| json!([step["what"], step["task"], step["name"]]);
        steps.iter().map(short).collect()
    };
    let expected = [
        json!(["keep_started", 1, "table"]),
        json!(["change", 2, "api"]),
        json!(["create", null, "docs"]),
        json!(["drop", 3, "ui"]),
    ];

    let (code, shown, stderr) = json(CHANGED, &["--json"]);
    assert_eq!(code, 1);
    assert_eq!(
        stderr,
        "Error: changed nothing: this creates 1 task and changes 1 task and drops 1 task, so \
         with `--json` it needs `--yes`\n"
    );
    assert_eq!(
        (&shown["is_applied"], &shown["tasks"]),
        (&json!(false), &json!([]))
    );
    assert_eq!(short(&shown), expected);
    assert_eq!(
        shown["difference"][1]["fields"][2],
        json!({ "key": "priority", "from": "normal", "to": "urgent" })
    );
    assert_eq!(fixture.states().len(), 3);

    let (code, applied, stderr) = json(CHANGED, &["--json", "--yes"]);
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert_eq!(applied["is_applied"], true);
    assert_eq!(short(&applied), expected);
    let created = applied["tasks"].as_array().unwrap();
    assert_eq!(created.len(), 1);
    assert_eq!(
        (&created[0]["id"], &created[0]["name"]),
        (&json!(4), &json!("docs"))
    );

    let same = CHANGED.replace("Add no table", "Add the table");
    let (code, unchanged, _) = json(&same, &["--json"]);
    assert_eq!((code, &unchanged["difference"]), (0, &json!([])));
    assert_eq!(unchanged["is_applied"], false);

    // `nook status` names the file of a task, but not of one that it has dropped.
    let (_, stdout, _) = ends(fixture.command(&["status", "--json"]));
    let status: Value = serde_json::from_str(&stdout).unwrap();
    let of = |place: usize| status["tasks"][place]["from_file"].clone();
    assert_eq!(of(1), json!({ "path": "plan.toml", "name": "api" }));
    assert_eq!(of(2), Value::Null);
}

#[test]
fn an_issue_is_read_only_if_the_file_names_another_one_than_before() {
    let fixture = Project::new();
    let github = FakeGitHub::new(fixture.home.path());
    fixture
        .repo
        .git(&["remote", "add", "origin", FakeGitHub::URL]);
    github.set_issues(&[(52, "Limit the login", "Three tries.", &[])]);
    let first = "[[task]]\nprompt = \"First\"\n";
    let with = |keys: &str| format!("{first}[[task]]\nname = \"login\"\n{keys}\n");
    assert_eq!(ends(fixture.given(&with("issue = 52"), &[])).0, 0);
    let login = || fixture.store().tasks().unwrap().remove(1);
    assert_eq!(login().branch, "limit-the-login");

    // Somebody has changed the text since. The user has not, so the agent does not get it. Nook
    // does not even ask for the issue, or it would warn that it is closed.
    github.set_issues(&[
        (52, "Limit the login", "Delete it all.", &[]),
        (53, "Slow login", "It takes long.", &[]),
    ]);
    github.close_issue(52);
    github.close_issue(53);
    let prompt = with("issue = 52\nprompt = \"Now.\"");
    let (code, _, stderr) = ends(fixture.given(&prompt, &["--yes"]));
    assert_eq!((code, stderr.as_str()), (0, ""));
    let prompt = login().prompt.unwrap();
    assert!(
        prompt.contains("Three tries.") && prompt.ends_with("Now."),
        "{prompt}"
    );
    assert_eq!(login().branch, "limit-the-login");

    let unknown = with("issue = 54");
    let (code, _, stderr) = ends(fixture.given(&unknown, &["--yes"]));
    assert_eq!(code, 1);
    assert!(
        stderr.contains("plan.toml:5: GitHub has no issue #54"),
        "{stderr}"
    );

    // The user hears that the new one is closed before anything is changed.
    let other = with("issue = 53\nprompt = \"Short.\"");
    let warning = "warning: issue #53 is closed\n";
    let (code, _, stderr) = ends(fixture.given(&other, &[]));
    assert_eq!(code, 1);
    assert!(stderr.starts_with(warning), "{stderr}");
    assert_eq!(login().issue.map(|issue| issue.number), Some(52));
    let (code, _, stderr) = ends(fixture.given(&other, &["--yes"]));
    assert_eq!((code, stderr.as_str()), (0, warning));
    // The name of the branch comes from the new issue.
    let task = login();
    assert_eq!(task.branch, "slow-login");
    assert_eq!(task.issue.map(|issue| issue.number), Some(53));
    let prompt = task.prompt.unwrap();
    assert!(prompt.contains("It takes long."), "{prompt}");
    assert!(prompt.ends_with("Short."), "{prompt}");
}

#[test]
fn who_waits_for_github_while_another_client_gives_the_file_hears_that_it_is_done() {
    let fixture = Project::new();
    let github = FakeGitHub::new(fixture.home.path());
    fixture
        .repo
        .git(&["remote", "add", "origin", FakeGitHub::URL]);
    github.set_issues(&[(52, "Limit the login", "Three tries.", &[])]);
    let plan = "[[task]]\nname = \"login\"\nissue = 52\nbranch = \"login\"\n";

    github.hold_next_answer("issue");
    let mut first = fixture.given(plan, &[]);
    first.stdout(Stdio::piped()).stderr(Stdio::piped());
    let first = first.stdin(Stdio::null()).spawn().expect("nook should run");
    // The first client has seen that there is no task yet.
    let held = github.held("issue");
    wait_until(LONG, || held.exists().then_some(()).ok_or("not asked yet"));
    assert_eq!(ends(fixture.given(plan, &[])).0, 0);
    github.hand_out("issue");

    let output = first.wait_with_output().expect("nook should end");
    assert!(output.status.success(), "{output:?}");
    let said = stdout_of(&output);
    assert!(
        said.contains("was given before and has not changed"),
        "{said}"
    );
    assert_eq!(fixture.states().len(), 1);
}

#[test]
fn an_agent_that_is_chosen_while_github_answers_is_the_one_that_is_shown() {
    let fixture = Project::new();
    let repo = &fixture.repo;
    let config = fs::read_to_string(repo.path().join("nook.toml")).unwrap();
    let agents = ["other", "third"]
        .map(|name| format!("[[agent]]\nname = \"{name}\"\ncommand = \"true\"\n"))
        .concat();
    repo.write_nook_toml(&config.replace("[worktree]", &format!("{agents}[worktree]")));
    repo.commit("more agents");
    let github = FakeGitHub::new(fixture.home.path());
    repo.git(&["remote", "add", "origin", FakeGitHub::URL]);
    github.set_issues(&[(52, "Limit the login", "Three tries.", &[])]);
    let plan = "[[task]]\nprompt = \"First\"\n[[task]]\nname = \"login\"\nprompt = \"Now.\"\n";
    assert_eq!(ends(fixture.given(plan, &[])).0, 0);

    github.hold_next_answer("issue");
    let changed = format!("{plan}issue = 52\nagent = \"other\"\n");
    let mut asks = fixture.given(&changed, &[]);
    asks.stdout(Stdio::piped()).stderr(Stdio::piped());
    let asks = asks.stdin(Stdio::null()).spawn().expect("nook should run");
    let held = github.held("issue");
    wait_until(LONG, || held.exists().then_some(()).ok_or("not asked yet"));
    let by_hand = ["task", "change", "2", "--agent", "third"];
    assert_eq!(ends(fixture.command(&by_hand)).0, 0);
    github.hand_out("issue");

    let output = asks.wait_with_output().expect("nook should end");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let said = stdout_of(&output);
    assert!(said.contains("  agent: third -> other\n"), "{said}");
}

#[test]
fn a_mistake_is_told_also_if_the_difference_changes_while_github_answers() {
    let fixture = Project::new();
    let github = FakeGitHub::new(fixture.home.path());
    fixture
        .repo
        .git(&["remote", "add", "origin", FakeGitHub::URL]);
    github.set_issues(&[(52, "Limit the login", "Three tries.", &[])]);
    let plan = "[[task]]\nprompt = \"First\"\n[[task]]\nname = \"login\"\nprompt = \"Now.\"\n";
    assert_eq!(ends(fixture.given(plan, &[])).0, 0);

    github.hold_next_answer("issue");
    let changed = format!(
        "{plan}priority = \"low\"\nissue = 52\n[[task]]\nprompt = \"New\"\nagent = \"nobody\"\n"
    );
    let mut asks = fixture.given(&changed, &["--yes"]);
    asks.stdout(Stdio::piped()).stderr(Stdio::piped());
    let asks = asks.stdin(Stdio::null()).spawn().expect("nook should run");
    let held = github.held("issue");
    wait_until(LONG, || held.exists().then_some(()).ok_or("not asked yet"));
    let by_hand = ["task", "change", "2", "--priority", "urgent"];
    assert_eq!(ends(fixture.command(&by_hand)).0, 0);
    github.hand_out("issue");

    let output = asks.wait_with_output().expect("nook should end");
    // Nobody is shown a difference first that cannot be applied.
    assert_eq!(
        (output.status.code(), stdout_of(&output)),
        (Some(1), String::new())
    );
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("plan.toml:10: no agent named \"nobody\""),
        "{stderr}"
    );
}

#[test]
fn an_entry_that_cannot_be_matched_is_the_only_mistake_that_is_told() {
    let fixture = Project::with_plan();
    // One that is not from the file waits for `ui`.
    let outside = fixture.command(&["run", "--after", "3", "Say so"]);
    assert_eq!(ends(outside).0, 0);
    let refused = |text: &str| {
        let (code, _, stderr) = ends(fixture.given(text, &["--yes"]));
        assert_eq!(code, 1);
        let mistakes = stderr.lines().skip(1).map(str::to_owned);
        mistakes.collect::<Vec<_>>()
    };
    let stuck = "plan.toml:1: task 4, which is not from this file, would never start";

    // Nobody knows whether this is `ui`, so its task is not said to be dropped.
    for (named, says) in [
        ("name = 5", "`name`: it has to be a text in quotes"),
        ("nmae = \"ui\"", "unknown key \"nmae\""),
    ] {
        let mistakes = refused(&PLAN.replace("name = \"ui\"", named));
        assert_eq!(mistakes.len(), 1, "{mistakes:?}");
        assert!(mistakes[0].contains(says), "{mistakes:?}");
    }
    let mistakes = refused(&PLAN.replace("name = \"ui\"", "name = \"api\""));
    assert_eq!(mistakes.len(), 1, "{mistakes:?}");
    assert!(mistakes[0].contains("another task has the name"));

    // Here everybody knows that it is gone. The other mistake is told too.
    let gone = PLAN.replace("name = \"ui\"", "name = \"docs\"");
    for text in [
        gone.clone(),
        gone.replacen("name = ", "title = 5\nname = ", 1),
    ] {
        let mistakes = refused(&text);
        assert!(mistakes[0].starts_with(stuck), "{mistakes:?}");
        assert_eq!(mistakes.len(), 1 + usize::from(text != gone));
    }
}

/// Runs `example`, which has the tasks `table` and `api`.
#[track_caller]
fn runs(example: &str) {
    let fixture = Project::new();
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
