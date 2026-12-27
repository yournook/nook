//! The tests that need a real terminal run this test binary again on a
//! pseudo-terminal, with the name of one of the `child_*` tests, which do
//! nothing in a normal run.

use std::process::Command;
use std::time::Duration;

use nook_test_support::{Modes, SettingsRecord, TempHome, Terminal, TerminalOptions};

use super::with_terminal;

const LONG: Duration = Duration::from_secs(60);

/// What `with_terminal` is made to do in the child.
const CASE: &str = "NOOK_TUI_TERMINAL_CASE";

fn case() -> Option<String> {
    std::env::var(CASE).ok()
}

#[test]
fn child_runs_with_terminal() {
    let Some(case) = case() else { return };
    let result = with_terminal(|_, _| {
        println!("inside");
        match case.as_str() {
            "return" => Ok(()),
            "error" => anyhow::bail!("the helper fails"),
            "panic" => panic!("the helper panics"),
            other => panic!("no case {other}"),
        }
    });
    if let Err(error) = result {
        println!("error: {error}");
        std::process::exit(3);
    }
}

/// Runs the case in a terminal and returns what it showed, with the
/// settings before and after.
fn run(case: &str) -> (Terminal, SettingsRecord, TempHome) {
    run_on(case, &TerminalOptions::default())
}

fn run_on(case: &str, options: &TerminalOptions) -> (Terminal, SettingsRecord, TempHome) {
    let home = TempHome::new();
    let record = SettingsRecord::new(home.path());
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "terminal::tests::child_runs_with_terminal"])
        .args(["--nocapture", "--test-threads=1"])
        .env(CASE, case);
    let mut terminal = Terminal::spawn(record.wrap(&command), options);
    terminal.wait_for_exit(LONG);
    (terminal, record, home)
}

#[test]
fn the_terminal_is_given_back_when_the_work_returns() {
    let (terminal, record, _home) = run("return");

    assert_eq!(record.exit_code(), 0);
    assert_eq!(record.before(), record.after());
    assert_eq!(terminal.modes(), Modes::PLAIN);
    // What was drawn on the alternate screen is gone.
    assert!(!terminal.screen_text().contains("inside"));
}

#[test]
fn the_terminal_is_given_back_when_the_work_fails() {
    let (terminal, record, _home) = run("error");

    assert_eq!(record.exit_code(), 3);
    assert_eq!(record.before(), record.after());
    assert_eq!(terminal.modes(), Modes::PLAIN);
    assert!(terminal.screen_text().contains("error: the helper fails"));
}

#[test]
fn the_terminal_is_given_back_before_the_message_of_a_panic_is_printed() {
    let (terminal, record, _home) = run("panic");

    assert_eq!(record.exit_code(), 101);
    assert_eq!(record.before(), record.after());
    assert_eq!(terminal.modes(), Modes::PLAIN);
    let screen = terminal.screen_text();
    assert!(screen.contains("the helper panics"), "{screen}");
    assert!(!screen.contains("inside"), "{screen}");
}

/// How often `sequence` is in what the program printed.
fn times(terminal: &Terminal, sequence: &str) -> usize {
    let output = String::from_utf8_lossy(&terminal.output()).into_owned();
    output.matches(sequence).count()
}

#[test]
fn the_terminal_is_given_back_once_whatever_the_way_out() {
    for case in ["return", "error", "panic"] {
        let (terminal, _record, _home) = run(case);

        // Leaving the alternate screen twice would move the cursor to where
        // it was saved, over the message that follows.
        assert_eq!(times(&terminal, "\x1b[?1049h"), 1, "{case}: entered");
        assert_eq!(times(&terminal, "\x1b[?1049l"), 1, "{case}: left");
        assert_eq!(times(&terminal, "\x1b[?25h"), 1, "{case}: cursor shown");
        assert_eq!(times(&terminal, "\x1b[?2004l"), 1, "{case}: paste off");
        assert_eq!(times(&terminal, "\x1b[?1004h"), 1, "{case}: focus on");
        assert_eq!(times(&terminal, "\x1b[?1004l"), 1, "{case}: focus off");
    }
}

#[test]
fn exact_keys_are_turned_on_only_where_the_terminal_has_them_and_off_on_every_way_out() {
    for case in ["return", "error", "panic"] {
        let options = TerminalOptions::default().exact_keys(true);
        let (terminal, _record, _home) = run_on(case, &options);

        assert_eq!(times(&terminal, "\x1b[>1u"), 1, "{case}: on");
        assert_eq!(terminal.modes(), Modes::PLAIN, "{case}");
    }
    let (terminal, _record, _home) = run("return");
    assert_eq!(times(&terminal, "\x1b[>1u"), 0, "a terminal without them");

    let dumb = TerminalOptions::default().env("TERM", "dumb");
    let (terminal, _record, _home) = run_on("return", &dumb);
    assert_eq!(times(&terminal, "\x1b[?u"), 0, "a dumb one is not asked");
}
