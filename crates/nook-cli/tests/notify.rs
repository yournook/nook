//! Tests of what the terminal UI sends to the terminal when a task needs the user, on
//! a pseudo-terminal, against a real daemon and fake agents.
//!
//! That nothing is sent for something is shown by a later task that is told about: what
//! was sent until then is compared as a whole.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::{LONG, StopDaemon};
use nook_test_support::{
    FakeAgent, Step, TempHome, Terminal, TerminalOptions, TestRepo, git, stderr_of, wait_until,
};

/// The registered projects `app`, whose board is shown, and `other`. Each has an agent
/// for every way in which a task can end.
struct Fixture {
    home: TempHome,
    app: PathBuf,
    other: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let agents = [
            ("passes", FakeAgent::new().write("change", "x\n")),
            ("changes-nothing", FakeAgent::new()),
            ("breaks-the-gate", FakeAgent::new().write("broken", "x\n")),
            ("crashes", FakeAgent::new().exit(3)),
            (
                "waits",
                FakeAgent::new()
                    .write("ready", "")
                    .step(Step::WaitForFile(PathBuf::from("never"))),
            ),
        ];
        let mut config = "max_parallel = 4\n[pull_request]\nauto = false\n\
                          [[gate]]\nname = \"test\"\ncommand = \"test ! -e broken\"\n"
            .to_owned();
        for (name, agent) in agents {
            let script = agent.write_to(&home.path().join(name));
            let command = script.path().display();
            let entry = format!("[[agent]]\nname = \"{name}\"\ncommand = \"{command}\"\n");
            config.push_str(&entry);
        }
        let [app, other] = ["app", "other"].map(|name| {
            let repo = TestRepo::init(home.path().join(name));
            repo.git(&["config", "user.name", "Dev"]);
            repo.git(&["config", "user.email", "dev@example.com"]);
            repo.write_nook_toml(&config);
            repo.commit("initial commit");
            home.register_project(name, repo.path());
            repo.path().to_owned()
        });
        Self { home, app, other }
    }

    fn daemon(&self) -> StopDaemon<'_> {
        self.nook(&self.app, &["daemon", "start"]);
        StopDaemon(&self.home)
    }

    fn output(&self, repo: &Path, args: &[&str]) -> Output {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        let command = command.args(args).current_dir(repo);
        command.output().expect("nook should run")
    }

    #[track_caller]
    fn nook(&self, repo: &Path, args: &[&str]) {
        let output = self.output(repo, args);
        assert!(output.status.success(), "{}", stderr_of(&output));
    }

    /// Runs a task with `agent` to its end, whatever that is.
    fn run(&self, repo: &Path, agent: &str) {
        self.output(repo, &["run", "fix it", "--agent", agent, "--wait"]);
    }

    /// The board of `app`, once it follows both projects.
    fn board(&self, options: &TerminalOptions) -> Terminal {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command.current_dir(&self.app);
        let terminal = Terminal::spawn(command, &options.clone().size(30, 140));
        self.wait_until_both_are_followed(&terminal);
        terminal
    }

    /// Runs a task in each project that passes, and waits until the list counts them.
    fn wait_until_both_are_followed(&self, terminal: &Terminal) {
        let ready = |screen: &str| screen.matches('✓').count();
        let before = ready(&terminal.screen_text());
        for repo in [&self.app, &self.other] {
            self.run(repo, "passes");
        }
        terminal.wait_for(LONG, |screen| {
            let text = screen.contents();
            let counts = |name: &str| {
                text.lines()
                    .skip_while(|line| !line.contains(name))
                    .take(2)
                    .any(|line| line.chars().take(24).any(|char| char == '✓'))
            };
            let both = counts("1 app") && counts("2 other");
            (both && !text.contains("Connection lost") && ready(&text) >= before).then_some(())
        });
    }
}

/// What was sent to the terminal besides the frames.
fn sent(terminal: &Terminal) -> String {
    const BEGIN: &str = "\x1b[?2026h";
    const END: &str = "\x1b[?2026l";
    let output = String::from_utf8_lossy(&terminal.output()).into_owned();
    // What comes before the first frame sets the terminal up.
    let mut frames = output.split(BEGIN).skip(1);
    let after = |frame: &str| Some(frame.split_once(END)?.1.to_owned());
    frames.by_ref().filter_map(after).collect()
}

#[track_caller]
fn wait_until_sent(terminal: &Terminal, expected: &str) {
    wait_until(LONG, || {
        let sent = sent(terminal);
        if sent.len() >= expected.len() {
            Ok(())
        } else {
            Err(sent)
        }
    });
    assert_eq!(sent(terminal), expected);
}

/// The bytes for task `id` of `other`, which ended with `state` for `reason`.
fn about(id: u64, state: &str, reason: &str) -> String {
    format!("\x1b]9;nook: other · task {id} {state} · fix it · {reason}\x1b\\\x07")
}

const GATE_FAILED: &str = "checks failed: \"test\" exited with code 1";

#[test]
fn a_task_of_a_project_that_is_not_shown_is_told_once_when_it_needs_the_user() {
    let fixture = Fixture::new();
    let _stop = fixture.daemon();
    let terminal = fixture.board(&TerminalOptions::default());
    let mut expected = String::new();
    let base = git(&fixture.other, &["rev-parse", "HEAD"]);
    let nothing_changed = format!(
        "every check passed, but nothing changed compared to the base commit {}",
        base.trim()
    );

    // The task with the ID 1 has passed, and nothing was sent for that.
    for (id, agent, state, reason) in [
        (
            2,
            "changes-nothing",
            "needs review",
            nothing_changed.as_str(),
        ),
        (3, "breaks-the-gate", "failed", GATE_FAILED),
        (
            4,
            "crashes",
            "stopped with an error",
            "the agent exited with code 3",
        ),
    ] {
        fixture.run(&fixture.other, agent);
        expected += &about(id, state, reason);
        wait_until_sent(&terminal, &expected);
    }
}

#[test]
fn a_task_that_the_user_stops_or_rejects_is_not_told() {
    let fixture = Fixture::new();
    let _stop = fixture.daemon();
    fixture.run(&fixture.other, "changes-nothing");
    let terminal = fixture.board(&TerminalOptions::default());

    fixture.nook(&fixture.other, &["task", "reject", "1", "--reason", "no"]);
    fixture.nook(&fixture.other, &["run", "fix it", "--agent", "waits"]);
    let ready = fixture.home.nook_dir().join("worktrees/other/nook-3/ready");
    wait_until(LONG, || ready.exists().then_some(()).ok_or("no agent runs"));
    fixture.nook(&fixture.other, &["task", "stop", "3"]);

    fixture.run(&fixture.other, "breaks-the-gate");
    wait_until_sent(&terminal, &about(4, "failed", GATE_FAILED));
}

#[test]
fn tasks_that_waited_before_the_ui_or_the_daemon_started_are_not_told() {
    let fixture = Fixture::new();
    let _stop = fixture.daemon();
    fixture.run(&fixture.other, "changes-nothing");
    let terminal = fixture.board(&TerminalOptions::default());

    fixture.nook(&fixture.app, &["daemon", "stop"]);
    terminal.wait_for_text(LONG, "Connection lost");
    // This starts a daemon, and the task waits before or after the UI is back.
    fixture.nook(&fixture.app, &["daemon", "start"]);
    terminal.wait_for(LONG, |screen| {
        (!screen.contents().contains("Connection lost")).then_some(())
    });
    terminal.send(b"2");
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        (text.contains("nook other") && !text.contains("Connection lost")).then_some(())
    });

    fixture.run(&fixture.other, "breaks-the-gate");
    wait_until_sent(&terminal, &about(3, "failed", GATE_FAILED));
}

#[test]
fn the_settings_the_focus_and_tmux_reach_what_is_sent() {
    let fixture = Fixture::new();
    let _stop = fixture.daemon();
    let settings = fixture.home.nook_dir().join("nook.toml");
    let in_tmux = TerminalOptions::default().env("TMUX", "/tmp/tmux-1/default,1,0");
    std::fs::write(&settings, "[notify]\nsound = false\n").unwrap();
    let silent = fixture.board(&in_tmux);
    std::fs::write(&settings, "[notify]\ndesktop = true\n").unwrap();
    let focused = fixture.board(&TerminalOptions::default());
    // The key after the report shows that the report was taken in.
    focused.send(b"\x1b[Iq");
    focused.wait_for_text(LONG, "Press q again");

    fixture.run(&fixture.other, "breaks-the-gate");

    let text = format!("nook: other · task 3 failed · fix it · {GATE_FAILED}");
    let wrapped = format!("\x1bPtmux;\x1b\x1b]9;{text}\x1b\x1b\\\x1b\\");
    wait_until_sent(&silent, &wrapped);
    wait_until_sent(&focused, "\x07");
}

#[test]
fn settings_that_cannot_be_read_do_not_keep_the_board_from_opening() {
    let fixture = Fixture::new();
    let _stop = fixture.daemon();
    let settings = fixture.home.nook_dir().join("nook.toml");
    std::fs::write(settings, "[notify]\nsound = 1\n").unwrap();
    let mut command = fixture.home.command(env!("CARGO_BIN_EXE_nook"));
    command.current_dir(&fixture.app);
    let terminal = Terminal::spawn(command, &TerminalOptions::default().size(30, 140));
    terminal.wait_for_text(LONG, "notify.sound: expected a boolean");
}
