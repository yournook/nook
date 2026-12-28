//! Tests of `nook task history`, through the binary and the daemon. They protect
//! `docs/task-history.md#what-the-command-shows` and `docs/status-json/history.md`.

mod common;

use std::process::Command;

use common::{LONG, StopDaemon, succeed, wait_for_details};
use nook_test_support::{TempHome, Terminal, TerminalOptions, TestRepo, write_executable};
use serde_json::Value;

const DOCUMENT: &str = include_str!("../../../docs/status-json/history.md");

struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// A project whose agent does only in its second run what the gate asks for, and which retries
    /// a task once.
    fn new() -> Self {
        let home = TempHome::new();
        let agent = home.path().join("agent.sh");
        let script = "#!/bin/sh\ntest ! -e added || touch fixed\necho x >> added\n";
        write_executable(&agent, script);
        let repo = TestRepo::init(home.path().join("app"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "[pull_request]\nauto = false\n\
             [[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [[gate]]\nname = \"test\"\ncommand = \"test -e fixed || exit 101\"\n\
             [retry]\nmax = 1\nwait = \"1s\"\n",
            agent.display(),
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(self.repo.path());
        command
    }

    #[track_caller]
    fn nook(&self, args: &[&str]) -> String {
        let output = self.command(args).output();
        succeed(&output.expect("nook should run"))
    }
}

/// `text` without the times of day, and without the lines that name a day, of which there are some
/// if the test runs over midnight.
fn without_times(text: &str) -> Vec<&str> {
    let is_day = |line: &&str| !line.starts_with(' ') && line.as_bytes().get(2) != Some(&b':');
    let lines = text.lines().filter(|line| !is_day(line));
    lines
        .map(|line| {
            if line.starts_with(' ') {
                line
            } else {
                &line[5..]
            }
        })
        .collect()
}

#[test]
fn a_task_that_nook_retried_shows_why_and_what_its_agent_was_told() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt"]);
    let status = || {
        let printed = fixture.nook(&["status", "1", "--json"]);
        let status: Value = serde_json::from_str(&printed).expect("the output is JSON");
        status["task"].clone()
    };
    wait_for_details(LONG, &fixture.home, 1, status, |task| {
        task["state"] == "passed"
    });

    let text = fixture.nook(&["task", "history", "1"]);
    assert_eq!(
        without_times(&text),
        [
            "  ✗ stopped     test: exit code 101",
            "  ↻ retried     by itself, 1 of 1",
            "       told: the log of the gate",
            "  ✓ gates passed",
        ]
    );

    // Its width decides in a terminal. One that does not know its width says 0.
    let shown_with = |cols: u16| {
        let mut shell = fixture.home.command("sh");
        let script = format!("stty cols {cols}; exec \"$0\" task history 1");
        shell.args(["-c", &script, env!("CARGO_BIN_EXE_nook")]);
        shell.current_dir(fixture.repo.path());
        let options = TerminalOptions::default().size(24, 100);
        let mut terminal = Terminal::spawn(shell, &options);
        assert!(terminal.wait_for_exit(LONG).success());
        terminal.wait_for_text(LONG, "gates passed");
        terminal.screen_text()
    };
    assert!(shown_with(60).contains("\n       by itself, 1 of 1"));
    for wide in [61, 0] {
        let shown = shown_with(wide);
        let is_wide = shown.contains("↻ retried     by itself, 1 of 1");
        assert!(is_wide, "{wide}: {shown}");
    }

    let printed = fixture.nook(&["task", "history", "1", "--json"]);
    let mut json: Value = serde_json::from_str(&printed).expect("the output is JSON");
    let entries = json["entries"].as_array_mut().expect("there is a list");
    let mut before = 0;
    // The document has one entry a minute.
    for (entry, minute) in entries.iter_mut().zip(0_u64..) {
        let at = entry["at_ms"].as_u64().expect("a number");
        assert!(at > 0 && at >= before, "{at} is before {before}");
        before = at;
        entry["at_ms"] = (1_800_000_000_000 + minute * 60_000).into();
    }
    let example = DOCUMENT.split("```json\n").nth(1).expect("an example");
    let example = example.split("```").next().expect("split yields one part");
    let documented: Value = serde_json::from_str(example).expect("valid JSON");
    assert_eq!(json, documented, "update docs/status-json/history.md");
    let fields = documented["entries"][0].as_object().expect("an object");
    let around = documented.as_object().expect("an object");
    for key in fields.keys().chain(around.keys()) {
        assert!(DOCUMENT.contains(&format!("| `{key}` |")), "{key}");
    }
}
