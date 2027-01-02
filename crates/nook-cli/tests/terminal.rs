//! Tests of `nook terminal`. They protect `docs/terminal-ui/terminal.md`.

mod common;

use std::fs;

use common::LONG;
use common::project::Project;
use nook_test_support::{
    FakeAgent, Step, Terminal, TerminalOptions, is_live_process, run_until_stopped, wait_until,
};

impl Project {
    /// Its agent adds a file, and its gate wants one more, `corrected`.
    fn new() -> Self {
        let gate = "[[gate]]\nname = \"test\"\ncommand = \"test -e corrected\"\n";
        let fixture = Self::with_agent(&FakeAgent::new().write("added", "x\n"), gate);
        fixture.repo.set_user();
        fixture.nook(&["run", "a prompt", "--wait"], 4);
        fixture
    }

    #[track_caller]
    fn terminal(&self, args: &[&str]) -> Terminal {
        let terminal = self.open(&[&["terminal"], args].concat(), 40, 132);
        // Its prompt. What is typed before that gets lost.
        terminal.wait_for_text(LONG, "$");
        terminal
    }
}

/// The shell writes `done` once `command` has succeeded. What is typed does not have the word.
#[track_caller]
fn runs(terminal: &Terminal, command: &str) {
    terminal.send(format!("{command} && echo do''ne\r").as_bytes());
    terminal.wait_for_text(LONG, "done");
}

#[track_caller]
fn ends(mut terminal: Terminal, keys: &[u8], says: &str) {
    terminal.send(keys);
    let status = terminal.wait_for_exit(LONG);
    let screen = terminal.screen_text();
    assert!(status.success() && screen.contains(says), "{screen}");
}

const CORRECTS: &str = "echo x > corrected && git add -A && git commit -qm 'Correct it'";

#[test]
fn a_person_corrects_a_task_in_its_terminal_and_the_gates_judge_the_commit() {
    let fixture = Project::new();
    let terminal = fixture.terminal(&["1"]);
    runs(&terminal, CORRECTS);
    let left = "left the terminal of task 1, which stays open";
    ends(terminal, b"\x07q", left);

    // This looks at the branch at once.
    assert_eq!(fixture.details(1)["has_terminal"], true);
    let list = fixture.prints(&["status"]);
    assert!(list.contains("terminal open"), "{list}");
    assert!(list.contains("1 commit by you"), "{list}");
    fixture.nook(&["task", "recheck", "1"], 0);
    fixture.wait_for_state(1, "passed");

    // It is the same shell, with what it had on its screen.
    let terminal = fixture.terminal(&["1"]);
    terminal.wait_for_text(LONG, "done");
    ends(terminal, b"exit\r", "the terminal of task 1 is closed");
    assert_eq!(fixture.details(1)["has_terminal"], false);
}

#[test]
fn a_terminal_of_the_clone_is_closed_from_elsewhere_and_a_closed_task_has_none() {
    let fixture = Project::new();
    let terminal = fixture.terminal(&[]);
    runs(&terminal, "test -d .git");
    assert_eq!(fixture.json(&["status", "--json"])["has_terminal"], true);
    let closed = fixture.prints(&["terminal", "--close"]);
    assert_eq!(closed, "the terminal of app is closed\n");
    ends(terminal, b"", "the terminal of app is closed");
    let closed = fixture.prints(&["terminal", "--close"]);
    assert_eq!(closed, "the terminal of app was not open\n");

    fixture.nook(&["task", "drop", "1"], 0);
    let mut refused = fixture.open(&["terminal", "1"], 40, 132);
    assert!(!refused.wait_for_exit(LONG).success());
    let screen = refused.screen_text();
    let says = "`nook terminal` opens a terminal in the clone";
    assert!(screen.contains(says), "{screen}");
    let says = fixture.refused(&["terminal"]);
    assert!(says.contains("terminal"), "{says}");
}

#[test]
fn while_the_agent_works_there_the_last_row_says_so() {
    let agent = FakeAgent::new().step(Step::RunUntilStopped);
    let fixture = Project::with_agent(&agent, "");
    fixture.repo.set_user();
    fixture.nook(&["run", "a prompt"], 0);
    fixture.wait_for_state(1, "running");
    let terminal = fixture.terminal(&["1"]);
    let says = "The agent works here too. What you change now counts as its work";
    let screen = terminal.screen_text();
    let last = screen.trim_end().lines().last();
    assert_eq!(last.map(str::trim_end), Some(says), "{screen}");
    runs(&terminal, "test \"$(stty size)\" = '39 132'");
    ends(terminal, b"exit\r", "the terminal of task 1 is closed");
}

/// It can work in a worktree that the next daemon removes.
#[test]
fn what_ignores_the_end_of_a_killed_daemon_ends_when_the_next_one_starts() {
    let fixture = Project::new();
    let program = format!("echo $$ > ~/program-id\nexec {}\n", run_until_stopped());
    fixture.put("program", &program);
    let terminal = fixture.terminal(&["1"]);
    runs(&terminal, "{ nohup sh ~/program > ~/out 2>&1 & } ");
    fixture.wait_for_file("program-id");
    let left = "left the terminal of task 1, which stays open";
    ends(terminal, b"\x07q", left);
    let id = || fs::read_to_string(fixture.path("program-id")).unwrap();
    let id = wait_until(LONG, || id().trim().parse::<u32>());

    fixture.kill_daemon();
    assert!(is_live_process(id));
    fixture.prints(&["status"]);

    assert!(!is_live_process(id));
    assert_eq!(fixture.details(1)["has_terminal"], false);
}

/// The same from the board.
#[test]
fn a_person_opens_and_closes_it_in_the_terminal_ui() {
    let fixture = Project::new();
    let options = TerminalOptions::default().size(40, 132);
    let screen = Terminal::spawn(fixture.command(&[]), &options);
    screen.wait_for_text(LONG, "a prompt");
    screen.send(b"!");
    screen.wait_for_text(LONG, "Open a terminal in");
    screen.send(b"t");
    screen.wait_for_text(LONG, "Terminal of task 1");
    screen.wait_for_text(LONG, "$");
    runs(&screen, CORRECTS);
    screen.send(b"\x07q");
    screen.wait_for_text(LONG, "The terminal of task 1 is still open.");
    screen.wait_for_text(LONG, "terminal open");
    screen.send(b"!t");
    screen.wait_for_text(LONG, "done");
    screen.send(b"\x07f");
    screen.wait_for_text(LONG, "The terminal of task 1 is closed.");
    screen.send(b"c");
    screen.wait_for_text(LONG, "Correct it");
    screen.send(b"\r");
    fixture.wait_for_state(1, "passed");
}
