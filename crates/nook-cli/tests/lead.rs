//! Tests of `nook lead`, from the command through the daemon to a fake Claude Code and back. They
//! protect `docs/lead.md`.

mod common;

use std::fs;
use std::process::Command;

use common::{LONG, StopDaemon, fail, is_alive, pid_in_lock, succeed};
use nook_test_support::{
    TempHome, Terminal, TerminalOptions, TestRepo, wait_until, write_executable,
};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::Value;

const NOOK: &str = env!("CARGO_BIN_EXE_nook");

/// The fake lead. It says at its beginning what it does for each line that a person types.
const AGENT: &str = include_str!("../../nook-test-support/lead.pl");

/// The project `app`, whose agent is [`AGENT`].
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new() -> Self {
        Self::with("\"--\"")
    }

    /// One whose agent gets these arguments, as in TOML, when a person talks with it.
    fn with(args: &str) -> Self {
        let home = TempHome::new();
        let (agent, script) = (home.path().join("claude"), home.path().join("claude.pl"));
        fs::write(&script, AGENT).expect("the script should be written");
        let runs = format!("#!/bin/sh\nexec perl '{}' \"$@\"\n", script.display());
        write_executable(&agent, &runs);
        let repo = TestRepo::init(home.path().join("app"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"claude\"\nkind = \"claude-code\"\ncommand = \"{}\"\n\
             args = [\"--\", \"{{prompt}}\"]\ninteractive_args = [{args}, \"{{prompt}}\"]\n",
            agent.display(),
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(NOOK);
        command
            .args(args)
            .env("SHELL", "/bin/sh")
            .current_dir(self.repo.path());
        command
    }

    #[track_caller]
    fn nook(&self, args: &[&str]) -> String {
        let output = self.command(args).output();
        succeed(&output.expect("nook should run"))
    }

    /// `nook lead`, once the terminal shows `text`.
    #[track_caller]
    fn talk(&self, text: &str) -> Terminal {
        let options = TerminalOptions::default().size(40, 240);
        let terminal = Terminal::spawn(self.command(&["lead"]), &options);
        terminal.wait_for_text(LONG, text);
        terminal
    }

    #[track_caller]
    fn wait_for_state(&self, expected: &str) {
        wait_until(LONG, || {
            let status = self.nook(&["status", "1", "--json"]);
            let status: Value = serde_json::from_str(&status).expect("the output is JSON");
            let state = status["task"]["state"].as_str().map(str::to_owned);
            if state.as_deref() == Some(expected) {
                Ok(())
            } else {
                Err(state)
            }
        });
    }
}

/// Sends the `message`, and waits for the answer.
#[track_caller]
fn asks(terminal: &Terminal, message: &str) {
    terminal.send(format!("{message}\r").as_bytes());
    terminal.wait_for_text(LONG, &format!("answer to <{message}>"));
}

/// Leaves the lead with ctrl+g q, and returns what is on the screen then.
#[track_caller]
fn leaves(mut terminal: Terminal) -> String {
    terminal.send(b"\x07q");
    let status = terminal.wait_for_exit(LONG);
    assert!(status.success(), "{}", terminal.screen_text());
    terminal.screen_text()
}

#[test]
fn a_person_talks_with_the_lead_leaves_it_comes_back_and_begins_anew() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let nothing = fixture.nook(&["lead", "clear"]);
    assert_eq!(nothing, "there is no conversation with the lead of app\n");
    let terminal = fixture.talk("is new");
    // It is in the project itself, as if the person had started it.
    asks(&terminal, "run echo it was here > note");
    let screen = leaves(terminal);
    assert!(
        screen.contains("left the lead of app, which goes on"),
        "{screen}"
    );
    let note = fs::read_to_string(fixture.repo.path().join("note"));
    assert_eq!(note.expect("the note is there"), "it was here\n");

    // The same program is still there.
    let mut terminal = fixture.talk("answer to <run echo it was here > note>");
    assert!(!terminal.screen_text().contains("goes on"));
    terminal.send(b"\x04");
    assert!(terminal.wait_for_exit(LONG).success());
    let screen = terminal.screen_text();
    let says = "the lead of app has ended; `nook lead` starts it again";
    assert!(screen.contains(says), "{screen}");

    // It is cleared for whoever talks.
    let mut terminal = fixture.talk("goes on");
    let cleared = fixture.nook(&["lead", "clear"]);
    let says = "ended the conversation with the lead of app; the next one is new\n";
    assert_eq!(cleared, says);
    terminal.wait_for_exit(LONG);
    leaves(fixture.talk("is new"));
}

#[test]
fn a_lead_makes_a_task_and_decides_about_it_after_its_program_has_asked() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.talk("is new");
    asks(&terminal, &format!("run '{NOOK}' run 'Fix it'"));
    fixture.wait_for_state("needs_review");
    asks(
        &terminal,
        &format!("run '{NOOK}' task approve 1 --reason fine"),
    );
    fixture.wait_for_state("passed");
    asks(&terminal, &format!("run '{NOOK}' task drop 1"));
    fixture.wait_for_state("dropped");
    leaves(terminal);
}

#[test]
fn a_lead_whose_program_does_not_ask_decides_nothing_and_names_the_command() {
    let fixture = Fixture::with("\"--permission-mode\", \"dontAsk\", \"--\"");
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.talk("is new");
    asks(&terminal, &format!("run '{NOOK}' run 'Fix it'"));
    fixture.wait_for_state("needs_review");
    asks(&terminal, &format!("run '{NOOK}' task approve 1"));
    let screen = terminal.screen_text();
    let says = "they can run `nook task approve 1` in another terminal";
    assert!(screen.contains(says), "{screen}");
    fixture.wait_for_state("needs_review");
    // A person can.
    fixture.nook(&["task", "approve", "1"]);
    leaves(terminal);
}

/// `docs/terminal-ui/lead.md`
#[test]
fn a_person_talks_with_the_lead_in_the_terminal_ui_and_clears_it() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let options = TerminalOptions::default().size(40, 132);
    let mut screen = Terminal::spawn(fixture.command(&[]), &options);
    screen.wait_for_text(LONG, "No open tasks.");
    screen.send(b"i");
    screen.wait_for_text(LONG, "talk to  p lead of app   esc cancel");
    screen.send(b"p");
    screen.wait_for_text(LONG, "is new");
    asks(&screen, "hello");
    screen.send(b"\x07q");
    screen.wait_for_text(LONG, "The lead of app is still there. i goes back to it.");

    // It is the same program after Nook was closed, and from the list.
    screen.send(b"qq");
    screen.wait_for_exit(LONG);
    let screen = Terminal::spawn(fixture.command(&[]), &options);
    screen.wait_for_text(LONG, "No open tasks.");
    screen.send(b"\x10i");
    screen.wait_for_text(LONG, "answer to <hello>");
    assert!(!screen.screen_text().contains("goes on"));
    screen.send(b"\x07c");
    screen.wait_for_text(LONG, "The conversation with the lead of app is cleared.");
    screen.send(b"i");
    screen.wait_for_text(LONG, "is new");
}

#[test]
fn after_a_daemon_was_killed_the_conversation_goes_on_and_nothing_runs_twice() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let mut terminal = fixture.talk("is new");
    asks(&terminal, "hello");
    // It ignores that its terminal is gone, as a program can.
    terminal
        .send(b"run trap '' HUP; echo $$ > \"$HOME/p\"; mv \"$HOME/p\" \"$HOME/pid\"; sleep 600\r");
    let file = fixture.home.path().join("pid");
    let pid = wait_until(LONG, || fs::read_to_string(&file));
    let pid = Pid::from_raw(pid.trim().parse().unwrap()).unwrap();
    let daemon = pid_in_lock(&fixture.home).expect("the daemon runs");
    kill_process(daemon, Signal::KILL).expect("the daemon should be killed");
    let status = terminal.wait_for_exit(LONG);
    let screen = terminal.screen_text();
    assert!(!status.success(), "{screen}");
    assert!(screen.contains("lost the daemon"), "{screen}");
    assert!(is_alive(pid), "only the daemon was killed");

    let terminal = fixture.talk("goes on");
    assert!(!is_alive(pid), "the next daemon ended it");
    leaves(terminal);
}

#[test]
fn nobody_talks_without_a_terminal() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fail(
        &fixture
            .command(&["lead"])
            .output()
            .expect("nook should run"),
    );
    assert!(!fixture.home.nook_dir().join("leads").exists());
}
