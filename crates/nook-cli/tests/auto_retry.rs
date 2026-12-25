//! Tests of the retries that `[retry]` allows, through the binary and the daemon, with a fake
//! Claude Code that remembers a conversation by its ID.

mod common;

use std::fs;

use common::{LONG, StopDaemon, bash, pid_in_lock, task_id};
use nook_core::event::Event;
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_test_support::{
    Cli, FakeCli, TempHome, TestRepo, stderr_of, stdout_of, wait_until, wait_until_exists,
};
use rustix::process::{Signal, kill_process};
use serde_json::{Value, json};

/// Leaves a file that the gate `test` does not let pass, and removes it when it runs again.
const BAD_THEN_GOOD: &str = "if [ -e bad ]; then rm bad; echo x > added; else echo x > bad; fi";

/// The registered project `app` with `[retry]`, whose first retry comes after a second.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    agent: FakeCli,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let agent = FakeCli::write_to(&home.path().join("agent"), Cli::ClaudeCode);
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\nkind = \"claude-code\"\ncommand = \"{}\"\n\
             args = [\"--print\", \"--\", \"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"echo looked; test ! -e bad\"\n\
             [pull_request]\nauto = false\n\
             [retry]\nmax = 2\nwait = \"1s\"\n",
            agent.path().display()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo, agent }
    }

    /// Runs `nook` with `args`, which must exit with `code`, and returns what it printed.
    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> String {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        let output = command.args(args).current_dir(self.repo.path()).output();
        let output = output.expect("nook should run");
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        stdout_of(&output) + &stderr_of(&output)
    }

    /// The `task` of `nook status 1 --json`.
    #[track_caller]
    fn details(&self) -> Value {
        let printed = self.nook(&["status", "1", "--json"], 0);
        let mut json: Value = serde_json::from_str(&printed).expect("the output is JSON");
        json["task"].take()
    }

    fn kill_daemon(&self) {
        let pid = pid_in_lock(&self.home).expect("the daemon runs");
        kill_process(pid, Signal::KILL).expect("it is killed");
        wait_until(LONG, || {
            let is_gone = !common::is_alive(pid);
            is_gone.then_some(()).ok_or("the daemon runs")
        });
    }

    /// Task 1, once `is_so` holds for it.
    #[track_caller]
    fn wait_for(&self, is_so: impl Fn(&Value) -> bool) -> Value {
        wait_until(LONG, || {
            let details = self.details();
            if is_so(&details) {
                Ok(details)
            } else {
                Err(details)
            }
        })
    }
}

/// Whether the agent of the second run went on in the conversation of the first one.
fn goes_on(details: &Value) -> bool {
    let runs = &details["agent_runs"];
    assert!(runs[1]["session"].is_string(), "{runs}");
    runs[0]["session"] == runs[1]["session"]
}

#[test]
fn a_task_whose_gate_fails_goes_on_by_itself_in_its_conversation_and_passes() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.agent.will_call(&[bash(BAD_THEN_GOOD)]);

    fixture.nook(&["run", "The word is quince.", "--wait"], 4);

    let passed = fixture.wait_for(|task| task["state"] == "passed");
    assert_eq!(passed["runs"], 2);
    let retries = json!({ "had": 1, "left": 1, "same_gate": null });
    assert_eq!(passed["auto_retries"], retries);
    assert_eq!(passed["next_start"], Value::Null);
    assert!(goes_on(&passed));
    let said = fixture.agent.remembered();
    assert_eq!(said.len(), 2, "{said:?}");
    let told = &said[1];
    assert!(told.starts_with("You go on with task 1, "), "{told}");
    assert!(told.contains("test"), "{told}");
    assert!(told.contains("\n> looked"), "{told}");
    // The user did not write it.
    assert_eq!(passed["prompt"], Value::Null, "{passed:#}");
    let status = fixture.nook(&["status", "1"], 0);
    assert!(status.contains("\n  retries      1 of 2\n"), "{status}");
    let why = "began again  nook resumed the task by itself after: checks failed: \"test\"";
    assert!(status.contains(why), "{status}");
}

#[test]
fn an_agent_that_a_killed_daemon_left_goes_on_by_itself_in_its_conversation() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let never = wait_until_exists("never");
    let works = format!("if [ -e started ]; then echo x > added; else touch started; {never}; fi");
    fixture.agent.will_call(&[bash(&works)]);
    fixture.nook(&["run", "The word is quince."], 0);
    let nook = NookDir::new(fixture.home.nook_dir());
    let worktree = nook.worktrees(&common::project()).join("nook-1");
    let started = worktree.join("started");
    wait_until(LONG, || started.exists().then_some(()).ok_or("not there"));

    fixture.kill_daemon();

    // Starts the next daemon.
    let passed = fixture.wait_for(|task| task["state"] == "passed");
    assert_eq!(passed["runs"], 2);
    let retries = json!({ "had": 1, "left": 1, "same_gate": null });
    assert_eq!(passed["auto_retries"], retries);
    let why = "nook resumed the task by itself after: daemon stopped unexpectedly";
    assert_eq!(passed["began_again"], json!([why]));
    assert!(goes_on(&passed));
}

#[test]
fn a_retry_whose_conversation_is_gone_starts_a_new_one_without_asking() {
    let gone = "rm -f \"$HOME\"/agent/conversation-*";
    for forgets in [true, false] {
        let fixture = Fixture::new();
        let _stop = StopDaemon(&fixture.home);
        let command = if forgets {
            // The record is there, so only the agent finds out.
            fixture.agent.will_forget();
            BAD_THEN_GOOD.to_owned()
        } else {
            let gone = gone.replace("\"$HOME\"", &fixture.home.path().display().to_string());
            format!("{BAD_THEN_GOOD}; {gone}")
        };
        fixture.agent.will_call(&[bash(&command)]);

        fixture.nook(&["run", "The word is quince.", "--wait"], 4);

        let passed = fixture.wait_for(|task| task["state"] == "passed");
        assert_eq!(passed["runs"], 2);
        let said = fixture.agent.remembered();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].starts_with("Nook retries task 1 by itself, "));
        for part in ["quince", "## Gates that did not pass", "> looked"] {
            assert!(said[0].contains(part), "{part}: {said:?}");
        }
        assert!(!goes_on(&passed));
    }
}

#[test]
fn a_planned_retry_outlives_a_stopped_project_and_a_killed_daemon() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let [started, go] = ["started", "go"].map(|name| fixture.home.path().join(name));
    let gate = wait_until_exists(&format!("'{}'", go.display()));
    let waits = format!("touch '{}'; {gate}; echo x > added", started.display());
    fixture.agent.will_call(&[bash(&waits)]);
    fixture.agent.will_fail("something broke", "");
    fixture.nook(&["run", "do it"], 0);
    wait_until(LONG, || started.exists().then_some(()).ok_or("not there"));
    // The agent that runs comes to its end, but no other one starts.
    fixture.nook(&["project", "stop"], 0);
    fs::write(&go, "").expect("the file is written");

    let failed = fixture.wait_for(|task| task["state"] == "error");

    let planned = &failed["next_start"];
    assert_eq!(planned["why"], "auto_retry");
    assert!(planned["at_ms"].is_u64(), "{planned}");
    let retries = json!({ "had": 0, "left": 2, "same_gate": null });
    assert_eq!(failed["auto_retries"], retries);
    let status = fixture.nook(&["status", "1"], 0);
    assert!(status.contains("\n  retries   0 of 2, retry "), "{status}");

    fixture.kill_daemon();
    let after = fixture.details();
    assert_eq!(after["next_start"], *planned);
    assert_eq!(after["runs"], 1);
    fixture.agent.will_succeed();
    fixture.nook(&["project", "start"], 0);

    let passed = fixture.wait_for(|task| task["state"] == "passed");
    assert_eq!(passed["runs"], 2);
    let nook = NookDir::new(fixture.home.nook_dir());
    let store = EventStore::open(&nook, &common::project()).expect("the store should open");
    let events = store.events(task_id(1)).expect("the events are read");
    let by_itself = events.iter().filter(
        |recorded| matches!(&recorded.event, Event::StateChanged(change) if change.auto_retry),
    );
    assert_eq!(by_itself.count(), 1);
}
