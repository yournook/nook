//! Tests of the usage of Claude Code in the terminal UI, against a real daemon and a
//! fake `claude`.

mod common;

use std::fs;
use std::process::Command;

use common::{LONG, StopDaemon};
use nook_test_support::{
    TempHome, Terminal, TerminalOptions, TestRepo, live_processes_in_group, run_until_stopped,
    wait_until, write_executable,
};

/// What Claude Code answered once. The times of it are over, so a test moves them.
const RECORDED: &str = include_str!("../../nook-core/tests/fixtures/claude-usage.jsonl");

/// The registered project `app`, whose agent runs the fake `claude`.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// The fake `claude` adds a line to a file, and then runs `script`.
    fn new(script: &str) -> Self {
        let home = TempHome::new();
        let claude = home.path().join("claude");
        let asked = home.path().join("asked");
        let text = format!("#!/bin/sh\necho asked >> '{}'\n{script}\n", asked.display());
        write_executable(&claude, &text);
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"main\"\ncommand = \"{}\"\nargs = [\"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            claude.display()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command
            .args(args)
            .env("SHELL", "/bin/sh")
            .current_dir(self.repo.path());
        command
    }

    fn start(&self) -> StopDaemon<'_> {
        let started = self.command(&["daemon", "start"]).status();
        assert!(started.expect("nook should run").success());
        StopDaemon(&self.home)
    }

    fn open(&self) -> Terminal {
        let size = TerminalOptions::default().size(30, 110);
        Terminal::spawn(self.command(&[]), &size)
    }

    /// How often the fake `claude` was asked.
    fn asked(&self) -> usize {
        let asked = fs::read_to_string(self.home.path().join("asked"));
        asked.unwrap_or_default().lines().count()
    }
}

#[test]
fn every_open_ui_shows_the_numbers_of_one_answer_and_r_asks_again() {
    let answer = RECORDED.replace("\"2026-12-", "\"2999-12-");
    let fixture = Fixture::new(&format!("cat <<'END'\n{answer}END"));
    let _stop = fixture.start();
    let listed = fixture.command(&["status"]).output();
    assert!(listed.expect("nook should run").status.success());
    assert_eq!(fixture.asked(), 0, "no UI is open");

    let first = fixture.open();
    first.wait_for_text(LONG, "claude  35%");
    let second = fixture.open();
    second.wait_for_text(LONG, "   52%");
    assert_eq!(fixture.asked(), 1);

    second.send(b"u");
    second.wait_for_text(LONG, "week (Fable)");
    second.wait_for_text(LONG, "credits          off");
    second.send(b"r");
    wait_until(LONG, || match fixture.asked() {
        2 => Ok(()),
        asked => Err(asked),
    });
    second.wait_for_text(LONG, "updated ");
    second.send(b"\x1b");
    first.wait_for_text(LONG, "   52%");
    assert_eq!(fixture.repo.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_later_failure_keeps_the_numbers_and_the_dialog_says_why_it_failed() {
    let answer = RECORDED.replace("\"2026-12-", "\"2999-12-");
    let fixture = Fixture::new(&format!(
        "[ -e \"$0-fails\" ] && echo 'Not logged in' >&2 && exit 1\ncat <<'END'\n{answer}END"
    ));
    let _stop = fixture.start();
    let terminal = fixture.open();
    terminal.wait_for_text(LONG, "claude  35%");

    fs::write(fixture.home.path().join("claude-fails"), "").unwrap();
    terminal.send(b"u");
    terminal.wait_for_text(LONG, "week (Fable)");
    terminal.send(b"r");
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        let all = [
            "last try failed",
            "exited with code 1: Not logged in",
            "week (Fable)",
            "claude  35%",
        ];
        all.iter().all(|part| text.contains(part)).then_some(())
    });
}

#[test]
fn the_board_shows_that_claude_is_asked_and_nothing_is_left_of_it_once_the_ui_is_gone() {
    let fixture = Fixture::new(&format!(
        "echo $$ > \"$0-group\"\n{} &\nwait",
        run_until_stopped()
    ));
    let _stop = fixture.start();
    let terminal = fixture.open();
    terminal.wait_for_text(LONG, "claude  -");
    let group: u32 = wait_until(LONG, || {
        let group = fs::read_to_string(fixture.home.path().join("claude-group"));
        group.unwrap_or_default().trim().parse()
    });
    assert_ne!(live_processes_in_group(group), [] as [u32; 0]);

    drop(terminal);

    wait_until(LONG, || match live_processes_in_group(group) {
        left if left.is_empty() => Ok(()),
        left => Err(left),
    });
}

#[test]
fn a_claude_that_fails_shows_no_number_and_the_ui_goes_on() {
    let fixture = Fixture::new("echo 'Not logged in' >&2\nexit 1");
    let _stop = fixture.start();
    let terminal = fixture.open();

    terminal.wait_for_text(LONG, "No open tasks.");
    terminal.send(b"u");
    let screen = terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        text.contains("exited with code 1: Not logged in")
            .then_some(text)
    });
    assert!(screen.contains("usage unavailable"), "{screen}");
    assert!(!screen.contains('%'), "{screen}");
    terminal.send(b"\x1b");
    // Sent at once, the two would be alt+n.
    terminal.wait_for(LONG, |screen| {
        (!screen.contents().contains("usage unavailable")).then_some(())
    });
    terminal.send(b"n");
    terminal.wait_for_text(LONG, "New task");
}
