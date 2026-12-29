//! Tests of `nook lead` with a fake Codex, which runs only the hooks that the person trusts. They
//! protect `docs/lead.md#a-lead-with-codex`.

mod common;

use std::fs;
use std::process::Command;

use common::{LONG, StopDaemon, succeed};
use nook_test_support::{
    Cli, FakeCli, TempHome, Terminal, TerminalOptions, TestRepo, write_executable,
};
use serde_json::Value;

/// The project `app`, whose agent is a fake Codex. The person has not trusted the hooks of Nook.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let agent = FakeCli::write_to(&home.path().join("agent"), Cli::Codex);
        agent.will_talk();
        // Its sandbox needs that on Linux.
        let bin = home.path().join("bin");
        fs::create_dir(&bin).expect("the directory should be created");
        write_executable(&bin.join("bwrap"), "#!/bin/sh\n");
        let profile = format!("PATH='{}':$PATH\n", bin.display());
        fs::write(home.path().join(".profile"), profile).expect("the profile should be written");
        fs::create_dir(home.path().join(".codex")).expect("the directory should be created");
        let repo = TestRepo::init(home.path().join("app"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"codex\"\nkind = \"codex\"\ncommand = \"{}\"\n\
             args = [\"exec\", \"--sandbox\", \"workspace-write\", \"{{prompt}}\"]\n\
             interactive_args = [\"--no-daemon\", \"{{prompt}}\"]\n",
            agent.path().display()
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
            .env_remove("CODEX_HOME")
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
        let options = TerminalOptions::default().size(60, 240);
        let terminal = Terminal::spawn(self.command(&["lead"]), &options);
        terminal.wait_for_text(LONG, text);
        terminal
    }

    /// Adds the lines that Nook has written for the first conversation to the settings of the person.
    fn trusts(&self) {
        let conversation = "leads/projects/app/conversations/1/agent.files/trust.toml";
        let lines = fs::read(self.home.nook_dir().join(conversation)).expect("Nook wrote them");
        let config = self.home.path().join(".codex/config.toml");
        fs::write(config, lines).expect("the settings should be written");
    }

    fn status(&self) -> Value {
        let printed = self.nook(&["lead", "status", "--json"]);
        serde_json::from_str(&printed).expect("the output is JSON")
    }

    fn commit(&self) -> String {
        self.repo.git(&["rev-parse", "HEAD"])[..12].to_owned()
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
fn a_person_talks_with_codex_leaves_comes_back_clears_and_has_a_task_made() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    // Nobody has trusted the hooks yet.
    let terminal = fixture.talk("is new");
    let screen = leaves(terminal);
    let says = "Codex did not trust all hooks of Nook for a lead when it started: ";
    assert!(screen.contains(says), "{screen}");
    fixture.trusts();
    fixture.nook(&["lead", "clear"]);

    let terminal = fixture.talk("is new");
    asks(&terminal, "hello");
    terminal.wait_for_text(LONG, &format!("reads {}", fixture.commit()));
    let screen = leaves(terminal);
    assert!(!screen.contains(says), "{screen}");
    let lead = &fixture.status()["leads"][0];
    assert_eq!(
        (&lead["agent"], &lead["state"]),
        (&"codex".into(), &"waiting".into())
    );

    // It is the same program, and the next message brings the next commit.
    fixture.repo.write("next", "x").commit("next");
    let terminal = fixture.talk("answer to <hello>");
    asks(&terminal, "run echo x > stray");
    terminal.wait_for_text(LONG, &format!("reads {}", fixture.commit()));
    let screen = leaves(terminal);
    let says = "Nook took away what the lead changed: stray; it is kept in ";
    assert!(screen.contains(says), "{screen}");

    let terminal = fixture.talk("answer to <hello>");
    fixture.nook(&["project", "stop"]);
    asks(&terminal, "task Retry failed uploads");
    let line = "+ task 1 for app · Retry failed uploads · queued";
    terminal.wait_for_text(LONG, line);
    terminal.wait_for_text(LONG, "It is in the queue: ");
    leaves(terminal);
    fixture.nook(&["task", "drop", "1"]);
    fixture.nook(&["project", "start"]);

    // The next daemon has only the ID that Codex has said.
    fixture.nook(&["daemon", "stop"]);
    let terminal = fixture.talk("goes on");
    leaves(terminal);
    fixture.nook(&["lead", "clear"]);
    let log = fixture.nook(&["lead", "log", "2"]);
    assert!(log.contains("answer to <hello>"), "{log}");
    leaves(fixture.talk("is new"));
    assert_eq!(fixture.repo.git(&["status", "--porcelain"]), "");
}

/// Codex runs none of the hooks then, and says nothing about it.
#[test]
fn a_lead_whose_hooks_nobody_trusts_makes_no_task_and_says_why() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.talk("is new");
    asks(&terminal, "task Retry failed uploads");
    terminal.wait_for_text(LONG, "this lead cannot make tasks");
    leaves(terminal);
    let status = fixture.nook(&["lead", "status"]);
    assert!(
        status.contains("you have not trusted the hooks of Nook in Codex"),
        "{status}"
    );
}
