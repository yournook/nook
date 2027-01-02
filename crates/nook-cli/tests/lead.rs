//! Tests of `nook lead` with a fake Claude Code. They protect `docs/lead.md`.

mod common;

use std::fs;

use common::project::Project;
use common::{LONG, fail, is_alive, pid_in_lock};
use nook_test_support::{
    TempHome, Terminal, TerminalOptions, TestRepo, fakes, wait_until, write_executable,
};
use rustix::process::{Pid, Signal, kill_process};

const NOOK: &str = env!("CARGO_BIN_EXE_nook");

impl Project {
    fn new() -> Self {
        Self::with("\"--\"")
    }

    /// The agent gets `args`, as in TOML, when a person talks with it.
    fn with(args: &str) -> Self {
        let home = TempHome::new();
        let agent = home.path().join("claude");
        let runs = format!("#!/bin/sh\nexec '{}' lead \"$@\"\n", fakes());
        write_executable(&agent, &runs);
        let settings = format!(
            "[[agent]]
name = \"claude\"
kind = \"claude-code\"
command = \"{{home}}/claude\"
\
             args = [\"--\", \"{{prompt}}\"]
interactive_args = [{args}, \"{{prompt}}\"]
"
        );
        Self::create(home, &[], &settings)
    }

    #[track_caller]
    fn talk(&self, text: &str) -> Terminal {
        let terminal = self.open(&["lead"], 40, 240);
        terminal.wait_for_text(LONG, text);
        terminal
    }
}

#[track_caller]
fn asks(terminal: &Terminal, message: &str) {
    terminal.send(format!("{message}\r").as_bytes());
    terminal.wait_for_text(LONG, &format!("answer to <{message}>"));
}

/// Leaves the lead with ctrl+g q.
#[track_caller]
fn leaves(mut terminal: Terminal) -> String {
    terminal.send(b"\x07q");
    let status = terminal.wait_for_exit(LONG);
    assert!(status.success(), "{}", terminal.screen_text());
    terminal.screen_text()
}

#[test]
fn a_person_talks_with_the_lead_leaves_it_comes_back_and_begins_anew() {
    let fixture = Project::new();
    let nothing = fixture.prints(&["lead", "clear"]);
    assert_eq!(nothing, "there is no conversation with the lead of app\n");
    let terminal = fixture.talk("is new");
    // The lead is in the project itself.
    asks(&terminal, "run echo it was here > note");
    let screen = leaves(terminal);
    assert!(
        screen.contains("left the lead of app, which goes on"),
        "{screen}"
    );
    let note = fs::read_to_string(fixture.repo.path().join("note"));
    assert_eq!(note.expect("the note is there"), "it was here\n");

    let mut terminal = fixture.talk("answer to <run echo it was here > note>");
    assert!(!terminal.screen_text().contains("goes on"));
    terminal.send(b"\x04");
    assert!(terminal.wait_for_exit(LONG).success());
    let screen = terminal.screen_text();
    let says = "the lead of app has ended; `nook lead` starts it again";
    assert!(screen.contains(says), "{screen}");

    let mut terminal = fixture.talk("goes on");
    let cleared = fixture.prints(&["lead", "clear"]);
    let says = "ended the conversation with the lead of app; the next one is new\n";
    assert_eq!(cleared, says);
    terminal.wait_for_exit(LONG);
    leaves(fixture.talk("is new"));
}

#[test]
fn a_lead_makes_a_task_and_decides_about_it_after_its_program_has_asked() {
    let fixture = Project::new();
    let terminal = fixture.talk("is new");
    asks(&terminal, &format!("run '{NOOK}' run 'Fix it'"));
    fixture.wait_for_state(1, "needs_review");
    asks(
        &terminal,
        &format!("run '{NOOK}' task approve 1 --reason fine"),
    );
    fixture.wait_for_state(1, "passed");
    asks(&terminal, &format!("run '{NOOK}' task drop 1"));
    fixture.wait_for_state(1, "dropped");
    leaves(terminal);
}

#[test]
fn a_lead_whose_program_does_not_ask_decides_nothing_and_names_the_command() {
    let fixture = Project::with("\"--permission-mode\", \"dontAsk\", \"--\"");
    let terminal = fixture.talk("is new");
    asks(&terminal, &format!("run '{NOOK}' run 'Fix it'"));
    fixture.wait_for_state(1, "needs_review");
    asks(&terminal, &format!("run '{NOOK}' task approve 1"));
    let screen = terminal.screen_text();
    let says = "they can run `nook task approve 1` in another terminal";
    assert!(screen.contains(says), "{screen}");
    fixture.wait_for_state(1, "needs_review");
    fixture.nook(&["task", "approve", "1"], 0);
    leaves(terminal);
}

#[test]
fn a_lead_cannot_use_the_terminal_of_a_person() {
    let fixture = Project::new();
    let shell = fixture.open(&["terminal"], 40, 240);
    shell.wait_for_text(LONG, "$");
    let terminal = fixture.talk("is new");
    for args in ["terminal --close", "terminal"] {
        // `script` gives the command a terminal of its own.
        let runs = format!("run script -q /dev/null '{NOOK}' {args} < /dev/null");
        let runs = if cfg!(target_os = "macos") {
            runs
        } else {
            format!("run script -qc \"'{NOOK}' {args}\" /dev/null < /dev/null")
        };
        asks(&terminal, &runs);
    }
    let screen = terminal.screen_text();
    assert!(
        !screen.contains("is closed") && !screen.contains("gets every key"),
        "{screen}"
    );
    assert_eq!(screen.matches("a person").count(), 2, "{screen}");
    shell.send(b"echo it goes o''n\r");
    shell.wait_for_text(LONG, "it goes on");
    leaves(terminal);
}

/// `docs/terminal-ui/lead.md`
#[test]
fn a_person_talks_with_the_lead_in_the_terminal_ui_and_clears_it() {
    let fixture = Project::new();
    let options = TerminalOptions::default().size(40, 132);
    let mut screen = Terminal::spawn(fixture.command(&[]), &options);
    screen.wait_for_text(LONG, "No open tasks.");
    screen.send(b"i");
    screen.wait_for_text(LONG, "Talk to  p Lead of app   esc Cancel");
    screen.send(b"p");
    screen.wait_for_text(LONG, "is new");
    asks(&screen, "hello");
    screen.send(b"\x07q");
    screen.wait_for_text(LONG, "The lead of app is still there. i goes back to it.");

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
fn a_person_talks_with_the_lead_of_a_group_from_anywhere_and_it_works_in_each_project() {
    let fixture = Project::new();
    let api = TestRepo::init(fixture.home.path().join("api"));
    api.set_user()
        .write("nook.toml", "")
        .commit("initial commit");
    fixture.home.register_project("api", api.path());
    // The agent of a group is in the settings for every project.
    let settings = fs::read_to_string(fixture.repo.path().join("nook.toml")).unwrap();
    fs::write(fixture.home.path().join(".nook/nook.toml"), settings).unwrap();
    fixture.nook(&["group", "add", "My shop", "app", "api"], 0);
    let anywhere = fixture.home.path();
    let options = TerminalOptions::default().size(40, 240);
    let talk = |text: &str| {
        let command = fixture.command_in(anywhere, &["lead", "--group", "my shop"]);
        let terminal = Terminal::spawn(command, &options);
        terminal.wait_for_text(LONG, text);
        terminal
    };
    let terminal = talk("is new");
    asks(&terminal, "run cat CLAUDE.md");
    let lists = format!(
        "- `api`: `{}`",
        fs::canonicalize(api.path()).unwrap().display()
    );
    assert!(
        terminal.screen_text().contains(&lists),
        "{}",
        terminal.screen_text()
    );
    let makes = format!(
        "run cd '{}' && '{NOOK}' run 'Fix it'",
        fixture.repo.path().display()
    );
    asks(&terminal, &makes);
    fixture.wait_for_state(1, "needs_review");
    let screen = leaves(terminal);
    assert!(
        screen.contains("left the lead of My shop, which goes on"),
        "{screen}"
    );

    // The group changes during the first talk, and stays so during the second one.
    let terminal = talk("answer to");
    fixture.nook(&["group", "add", "site", "api"], 0);
    for terminal in [terminal, talk("answer to")] {
        let screen = leaves(terminal);
        let says =
            "it was started with api, app; that the group has changed counts from its next start";
        assert!(screen.contains(says), "{screen}");
        assert!(
            screen.contains("`nook lead --group='My shop'` comes back to it"),
            "{screen}"
        );
    }
    let clear = ["lead", "clear", "--group", "My shop"];
    let cleared = fixture.nook_in(anywhere, &clear, 0);
    let says = "ended the conversation with the lead of My shop; the next one is new\n";
    assert_eq!(String::from_utf8_lossy(&cleared.stdout), says);
    // The next one starts with what the group has now, whatever the other group has.
    let screen = leaves(talk("is new"));
    assert!(screen.contains("which goes on"), "{screen}");
    assert!(!screen.contains("it was started with"), "{screen}");
    let refused = fixture.refused(&["lead", "clear", "--group", "shop"]);
    assert!(refused.contains("there is no group \"shop\""), "{refused}");
}

#[test]
fn after_a_daemon_was_killed_the_conversation_goes_on_and_nothing_runs_twice() {
    let fixture = Project::new();
    let mut terminal = fixture.talk("is new");
    asks(&terminal, "hello");
    // It ignores that its terminal is gone, as a program can.
    terminal
        .send(b"run trap '' HUP; echo $$ > \"$HOME/p\"; mv \"$HOME/p\" \"$HOME/pid\"; sleep 600\r");
    let file = fixture.path("pid");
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
    let fixture = Project::new();
    fail(
        &fixture
            .command(&["lead"])
            .output()
            .expect("nook should run"),
    );
    assert!(!fixture.home.nook_dir().join("leads").exists());
}
