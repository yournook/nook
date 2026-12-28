//! Tests of the usage of Claude Code and Codex in the terminal UI, against a real daemon and
//! a fake `claude` and `codex`.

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

    /// Adds the registered project `web`, whose agent runs `script` as a fake `codex`.
    fn with_codex(self, script: &str) -> Self {
        let codex = self.home.path().join("codex");
        write_executable(&codex, &format!("#!/bin/sh\n{script}\n"));
        let repo = TestRepo::init(self.home.path().join("web"));
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"main\"\nkind = \"codex\"\ncommand = \"{}\"\n\
             args = [\"exec\", \"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            codex.display()
        ));
        repo.commit("initial commit");
        self.home.register_project("web", repo.path());
        self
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

/// A fake `claude` that answers as the real one did, with times that are not over.
fn answering() -> String {
    let answer = RECORDED.replace("\"2026-12-", "\"2999-12-");
    format!("cat <<'END'\n{answer}END")
}

/// A fake `codex` that answers only what `codex app-server` is asked in the right order. The
/// 5 hours are used to `percent`, and end on 2100-01-01 at 12:00 UTC.
fn codex_with(percent: u32) -> String {
    let answer = format!(
        r#"{{"id":2,"result":{{"rateLimits":{{"limitId":"codex","primary":{{"usedPercent":{percent},"windowDurationMins":300,"resetsAt":4102488000}},"secondary":{{"usedPercent":12,"windowDurationMins":10080,"resetsAt":4102488000}}}}}}}}"#
    );
    format!(
        r#"[ "$*" = app-server ] || exit 1
while read -r line; do
    case "$line" in
        *'"initialize"'*) echo '{{"id":1,"result":{{}}}}'; is_known=1 ;;
        *'"account/rateLimits/read"'*) [ "$is_known" ] && echo '{answer}' ;;
    esac
done"#
    )
}

#[test]
fn the_board_shows_the_usage_of_codex_beside_that_of_claude_code() {
    let fixture = Fixture::new(&answering()).with_codex(&codex_with(30));
    let _stop = fixture.start();
    let size = TerminalOptions::default().size(30, 160);
    let terminal = Terminal::spawn(fixture.command(&[]), &size);
    terminal.wait_for_text(LONG, "claude  35%");
    terminal.wait_for_text(LONG, "codex  30%");
    terminal.send(b"u");
    terminal.wait_for_text(LONG, "week (Fable)");
    terminal.wait_for_text(LONG, "12%  Jan 1");
}

#[test]
fn a_project_with_opencode_that_comes_later_is_in_the_open_dialog() {
    let fixture = Fixture::new(&answering());
    let _stop = fixture.start();
    let terminal = fixture.open();
    terminal.wait_for_text(LONG, "claude  35%");
    terminal.send(b"u");
    terminal.wait_for_text(LONG, "week (Fable)");
    let repo = TestRepo::init(fixture.home.path().join("web"));
    repo.write_nook_toml(
        "[[agent]]\nname = \"main\"\nkind = \"opencode\"\ncommand = \"opencode\"\n\
         args = [\"run\", \"--standalone\", \"--\", \"{prompt}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
    );
    repo.commit("initial commit");

    let added = fixture
        .command(&["init"])
        .current_dir(repo.path())
        .output()
        .expect("nook should run");

    assert!(added.status.success(), "{added:?}");
    terminal.wait_for_text(LONG, "Nook does not know its usage");
}

#[test]
fn the_board_says_that_a_limit_of_codex_is_reached_and_when_it_ends() {
    let fixture = Fixture::new(&answering()).with_codex(&codex_with(100));
    let _stop = fixture.start();
    let terminal = fixture.open();
    terminal.wait_for_text(LONG, "codex  ! limit");
    terminal.send(b"u");
    terminal.wait_for_text(LONG, "No agent of Codex can work until Jan 1");
}

#[test]
fn a_codex_that_does_not_answer_holds_nothing_up_and_is_not_on_the_board() {
    let script = format!("echo $$ > \"$0-group\"\n{}", run_until_stopped());
    let fixture = Fixture::new(&answering()).with_codex(&script);
    let _stop = fixture.start();
    let terminal = fixture.open();
    // Its question is there before the answer of the other, and stays.
    wait_until(LONG, || {
        fs::read_to_string(fixture.home.path().join("codex-group"))
    });
    let board = terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        text.contains("claude  35%").then_some(text)
    });
    assert!(!board.contains("codex"), "{board}");
    terminal.send(b"u");
    terminal.wait_for_text(LONG, "Codex is asked. This can take 2 minutes.");
}

#[test]
fn every_open_ui_shows_the_numbers_of_one_answer_and_r_asks_again() {
    let fixture = Fixture::new(&answering());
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
    let fixture = Fixture::new(&format!(
        "[ -e \"$0-fails\" ] && echo 'Not logged in' >&2 && exit 1\n{}",
        answering()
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
