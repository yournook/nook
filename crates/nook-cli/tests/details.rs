//! Tests of the details of a task that the board opens, on a pseudo-terminal,
//! against a real daemon, real repositories, and fake agents.

mod common;

use std::path::Path;
use std::process::Command;

use common::{LONG, StopDaemon};
use nook_test_support::{
    FakeAgent, Step, TempHome, Terminal, TerminalOptions, TestRepo, stderr_of,
};

/// The registered project `app` with a running daemon.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// `settings` comes after the agent in `nook.toml`.
    fn new(home: TempHome, agent: &FakeAgent, settings: &str) -> Self {
        let agent = agent.write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        repo.write("tests/login.txt", "the old test\n");
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\nargs = [\"{{prompt}}\"]\n{settings}",
            agent.path().display()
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

    fn nook(&self, args: &[&str]) {
        let output = self.command(args).output().expect("nook should run");
        assert!(output.status.success(), "{}", stderr_of(&output));
    }

    /// Starts a task and opens its details once `card` is on the board.
    fn open(&self, card: &str) -> Terminal {
        self.nook(&["run", "change it"]);
        let terminal =
            Terminal::spawn(self.command(&[]), &TerminalOptions::default().size(40, 132));
        terminal.wait_for_text(LONG, card);
        terminal.send(b"\r");
        terminal.wait_for_text(LONG, "asked");
        terminal
    }
}

fn wait_until_gone(terminal: &Terminal, text: &str) {
    terminal.wait_for(LONG, |screen| {
        (!screen.contents().contains(text)).then_some(())
    });
}

#[test]
fn the_signals_lead_to_the_diff_of_the_file_and_to_the_log_of_the_gate() {
    let agent = FakeAgent::new().write("tests/login.txt", "the new test\n");
    let fixture = Fixture::new(
        TempHome::new(),
        &agent,
        "[[gate]]\nname = \"lint\"\ncommand = \"echo one warning; exit 3\"\non_fail = \"review\"\n\
         [[protect]]\npaths = [\"tests/**\"]\nreason = \"The tests are protected\"\n",
    );
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.open("? 1 ");

    terminal.wait_for_text(LONG, "one warning");
    terminal.wait_for_text(LONG, "2 reasons, 1 not looked at");

    terminal.send(b"j");
    terminal.wait_for_text(LONG, "-the old test");
    terminal.wait_for_text(LONG, "+the new test");
    terminal.wait_for_text(LONG, "2 reasons, all looked at");
}

#[test]
fn each_commit_of_a_task_shows_its_own_changes() {
    let mut agent = FakeAgent::new();
    for name in ["first", "second", "third"] {
        agent = agent
            .write(&format!("{name}.txt"), &format!("text of the {name}\n"))
            .commit(&format!("Add the {name}"));
    }
    let fixture = Fixture::new(
        TempHome::new(),
        &agent,
        "[[gate]]\nname = \"test\"\ncommand = \"true\"\n",
    );
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.open("✓ 1 ");
    terminal.wait_for_text(LONG, "commits  3");

    // Nothing more is added to the list after this.
    terminal.wait_for_text(LONG, "no pull request");
    // From the top past what was asked, the whole text, the reason, and the gate, to what the
    // agent did.
    terminal.send(b"gjjjj");
    for name in ["first", "second", "third"] {
        terminal.send(b"j");
        terminal.wait_for_text(LONG, &format!("+text of the {name}"));
        let screen = terminal.screen_text();
        assert_eq!(screen.matches("+text of the").count(), 1, "{screen}");
    }
}

#[test]
fn the_log_of_the_agent_is_followed_while_it_runs() {
    let home = TempHome::new();
    let gates = ["one", "two"].map(|name| home.path().join(name));
    let agent = FakeAgent::new()
        .step(Step::Stdout("the first line\n".to_owned()))
        .step(Step::WaitForFile(gates[0].clone()))
        .step(Step::Stdout("the second line\n".to_owned()))
        .step(Step::WaitForFile(gates[1].clone()))
        .step(Step::Stdout("the last line\n".to_owned()))
        .write("a.txt", "a\n");
    let gate = "[[gate]]\nname = \"test\"\ncommand = \"true\"\n";
    let fixture = Fixture::new(home, &agent, gate);
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.open("the agent works");
    terminal.wait_for_text(LONG, "the first line");
    open_gate(&gates[0]);
    terminal.wait_for_text(LONG, "the second line");
    // The choice of the user stays when the task goes on.
    terminal.send(b"G");
    open_gate(&gates[1]);
    terminal.wait_for_text(LONG, "the last line");
    terminal.wait_for_text(LONG, "✓ ready");

    terminal.send(b"q");
    wait_until_gone(&terminal, "the last line");
}

fn open_gate(gate: &Path) {
    std::fs::write(gate, "").expect("the gate should open");
}
