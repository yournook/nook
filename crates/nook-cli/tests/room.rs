//! Tests of tasks and gates that wait for space on the disk or for memory, through the binary and
//! the daemon. They protect `docs/task-model.md#space-and-memory`.

mod common;

use std::fs;

use common::LONG;
use common::project::Project;
use nook_test_support::{TempHome, stdout_of, wait_until, wait_until_exists};
use nook_test_support::{Terminal, TerminalOptions};
use serde_json::{Value, json};

const FULL: u64 = 3_140_000_000;
const ENOUGH: u64 = 5_000_000_000;

impl Project {
    fn new() -> Self {
        let settings = format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
             args = [\"-c\", '''{}\necho x > added''']\ninteractive_args = [\"-c\", \"true\"]\n\
             [worktree]\nreclaim = [\"out\"]\n[[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            wait_until_exists("\"{home}/go-$NOOK_TASK_ID\"")
        );
        Self::create(TempHome::new(), &[], &settings)
    }

    /// Lets the agent of the task `id` end.
    fn go(&self, id: u64) {
        let go = self.home.path().join(format!("go-{id}"));
        fs::write(go, "").expect("the file is written");
    }

    /// Waits until the field `name` of each task is as in `expected`.
    #[track_caller]
    fn wait_for_field(&self, name: &str, expected: &[Value]) {
        wait_until(LONG, || {
            let status = self.json(&["status", "--json"]);
            let tasks = status["tasks"].as_array().expect("there are tasks");
            let found: Vec<_> = tasks.iter().map(|task| task[name].clone()).collect();
            (found == expected).then_some(()).ok_or(status)
        });
    }
}

#[test]
fn a_task_waits_for_space_on_the_disk_says_why_and_starts_when_there_is_some() {
    let fixture = Project::new();
    fixture.home.set_room(FULL, false);

    let says = "queued task 1 on the branch nook/1, which waits for space on the disk\n";
    assert_eq!(fixture.prints(&["run", "a prompt"]), says);

    let why = "the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB";
    let next = json!({ "task": 1, "reason": why });
    assert_eq!(fixture.json(&["status", "--json"])["next"], next);
    let text = fixture.prints(&["status"]);
    assert!(text.contains(why), "{text}");
    let text = fixture.prints(&["status", "1"]);
    assert!(text.contains("  waiting for space on the disk\n"), "{text}");

    fixture.go(1);
    fixture.home.set_room(ENOUGH, false);
    fixture.wait_for_field("state", &[json!("passed")]);
    assert_eq!(fixture.json(&["status", "--json"])["next"], Value::Null);
}

#[test]
fn once_there_is_space_again_a_task_that_still_waits_says_what_holds_it_back_now() {
    let fixture = Project::new();
    fixture.prints(&["run", "a prompt"]);
    fixture.home.set_room(FULL, false);
    let says = "queued task 2 on the branch nook/2, which waits for space on the disk\n";
    assert_eq!(fixture.prints(&["run", "a prompt"]), says);

    let settings = fixture.home.nook_dir().join("nook.toml");
    fs::write(settings, "max_parallel_total = 1\n").expect("the settings are written");
    fixture.home.set_room(ENOUGH, false);
    let why = "as many tasks run over all projects as max_parallel_total allows, which is 1";
    fixture.prints(&["task", "change", "2", "--priority", "urgent"]);
    for args in [
        &["status"][..],
        &["status", "2"],
        &["status", "--json"],
        &["status", "2", "--json"],
    ] {
        let text = fixture.prints(args);
        assert!(text.contains(&format!("waiting because {why}")), "{text}");
        assert!(!text.contains("space on the disk"), "{text}");
    }

    fixture.go(1);
    fixture.go(2);
    fixture.wait_for_field("state", &[json!("passed"), json!("passed")]);
}

#[test]
fn a_gate_waits_for_memory_and_says_so_until_nothing_else_works() {
    let fixture = Project::new();
    for _ in 0..2 {
        fixture.prints(&["run", "a prompt"]);
    }
    fixture.home.set_room(ENOUGH, true);
    let says = "queued task 3 on the branch nook/3, which waits for memory\n";
    assert_eq!(fixture.prints(&["run", "a prompt"]), says);

    fixture.go(2);
    let waits = json!({
        "name": "test", "number": 1, "total": 1, "waits_for": { "memory": true }
    });
    fixture.wait_for_field("waiting_check", &[Value::Null, waits, Value::Null]);
    for args in [&["status"][..], &["status", "2"]] {
        let text = fixture.prints(args);
        assert!(text.contains("waits for memory"), "{text}");
    }

    fixture.go(1);
    fixture.go(3);
    fixture.wait_for_field("state", &["passed", "passed", "passed"].map(|it| json!(it)));
}

#[test]
fn who_starts_a_conversation_on_a_full_disk_is_warned() {
    let fixture = Project::new();
    fixture.home.set_room(FULL, true);

    let run = fixture.command(&["run", "--interactive"]);
    let mut terminal = Terminal::spawn(run, &TerminalOptions::default().size(24, 200));

    // The agent ends by itself, maybe before the terminal is attached, which is an error.
    let _ = terminal.wait_for_exit(LONG);
    let warning = "warning: the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB";
    terminal.wait_for_text(LONG, warning);
}

#[test]
fn without_the_variable_for_tests_the_disks_of_this_machine_are_measured() {
    let fixture = Project::new();
    let settings = fixture.home.nook_dir().join("nook.toml");
    let set = |min: &str| {
        let text = format!("min_free_disk = \"{min}\"\n");
        fs::write(&settings, text).expect("the settings are written");
    };
    // No machine has as much.
    set("1000000TB");
    let mut run = fixture.command(&["run", "a prompt"]);
    let output = run.env_remove("NOOK_ROOM_FILE").output();
    let said = stdout_of(&output.expect("nook should run"));
    assert!(
        said.ends_with(", which waits for space on the disk\n"),
        "{said}"
    );

    fixture.go(1);
    set("0");
    fixture.wait_for_field("state", &[json!("passed")]);
}
