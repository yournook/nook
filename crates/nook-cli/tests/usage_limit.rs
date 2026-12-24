//! Tests of an agent that stops at a usage limit, against a real daemon and a fake Claude Code
//! that ends as the real one does.

mod common;

use std::process::Command;

use common::{LONG, StopDaemon};
use nook_test_support::{
    Cli, FakeCli, TempHome, Terminal, TerminalOptions, TestRepo, stderr_of, stdout_of,
};

/// What Claude Code wrote at a limit into the file of its conversation. The limit is over, so
/// a test moves its end.
const RECORDED: &str = include_str!("../../nook-core/tests/fixtures/claude-limit.jsonl");

/// What it printed.
const SAID: &str = "You've hit your 5-hour limit · resets 4:40pm (Asia/Tokyo)\n";

/// What Nook says about any agent that exits with code 1.
const FAILED: &str = "the agent exited with code 1";

/// The registered project `app`. Its agent `fake` is of the kind `claude-code`, and `plain` is
/// the same program without a kind.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    agent: FakeCli,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let agent = FakeCli::write_to(&home.path().join("agent"), Cli::ClaudeCode);
        agent.will_call(&[]);
        let repo = TestRepo::init(home.path().join("repo"));
        let program = format!(
            "command = \"{}\"\nargs = [\"--\", \"{{prompt}}\"]\n",
            agent.path().display()
        );
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\nkind = \"claude-code\"\n{program}\
             [[agent]]\nname = \"plain\"\n{program}\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n"
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo, agent }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command
            .args(args)
            .env("SHELL", "/bin/sh")
            .current_dir(self.repo.path());
        command
    }

    /// Runs a task with `agent` to its end, and returns what `nook status` says of all tasks.
    #[track_caller]
    fn run(&self, agent: &str) -> String {
        let args = ["run", "--wait", "--agent", agent, "do it"];
        let output = self.command(&args).output().expect("nook should run");
        assert!(!output.status.success(), "{output:?}");
        self.status(&[])
    }

    #[track_caller]
    fn status(&self, args: &[&str]) -> String {
        let output = self.command(&[&["status"], args].concat()).output();
        let output = output.expect("nook should run");
        assert!(output.status.success(), "{}", stderr_of(&output));
        stdout_of(&output)
    }

    fn open(&self) -> Terminal {
        let size = TerminalOptions::default().size(40, 140);
        Terminal::spawn(self.command(&[]), &size)
    }
}

#[test]
fn an_agent_that_stops_at_a_limit_says_so_and_the_board_says_when_it_ends() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    // 2100-01-01 12:00 UTC, so it is this day in every time zone but the outermost.
    let transcript = RECORDED.replace("1793595600", "4102488000");
    assert_ne!(transcript, RECORDED);
    fixture.agent.will_fail(SAID, &transcript);

    let listed = fixture.run("fake");
    assert!(listed.contains("usage limit"), "{listed}");
    assert!(!listed.contains(FAILED), "{listed}");
    let one = fixture.status(&["1"]);
    assert!(
        one.contains("usage limit") && !one.contains(FAILED),
        "{one}"
    );

    // The fake agent does not answer the question for the usage.
    let terminal = fixture.open();
    terminal.wait_for_text(LONG, "limit reached, no agent can work until Jan 1");
    // On the card and in the details below it.
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        (text.matches("usage limit").count() >= 2 && !text.contains(FAILED)).then_some(())
    });
    terminal.send(b"t");
    terminal.wait_for_text(LONG, "The usage limit ends Jan 1");
}

#[test]
fn another_failure_and_another_agent_say_what_they_said_before() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let limit = RECORDED.replace("1793595600", "4102488000");
    // The text for people alone proves nothing.
    let other = r#"{"type":"assistant","message":{"content":[]}}"#;
    for (agent, transcript) in [("fake", other), ("plain", &limit)] {
        fixture.agent.will_fail(SAID, transcript);
        let listed = fixture.run(agent);
        assert!(listed.contains(FAILED), "{agent}: {listed}");
        assert!(!listed.contains("usage limit"), "{agent}: {listed}");
    }

    let terminal = fixture.open();
    let shown = terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        text.contains(FAILED).then_some(text)
    });
    assert!(!shown.contains("limit"), "{shown}");
}
