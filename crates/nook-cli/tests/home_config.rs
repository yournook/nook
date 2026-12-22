//! Tests of `~/.nook/nook.toml`, the settings for every project, through the
//! binary and the daemon that it starts.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Output;

use common::{LONG, StopDaemon};
use nook_core::config::ConfigFile;
use nook_core::event::{ConfigRecorded, Event};
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_core::task::{Task, TaskId, TaskState};
use nook_shell::Decision;
use nook_test_support::{
    AgentScript, FakeAgent, Step, TempHome, TestRepo, stderr_of, stdout_of, wait_until,
};
use serde_json::{Value, json};

/// The registered project `app`, whose repository has no `nook.toml`.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    agent: AgentScript,
}

impl Fixture {
    fn new(agent: &FakeAgent) -> Self {
        let home = TempHome::new();
        let agent = agent.write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        repo.write("README", "hi").commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo, agent }
    }

    /// An `[[agent]]` entry that runs the fake agent.
    fn agent_entry(&self) -> String {
        format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n",
            self.agent.path().display()
        )
    }

    fn write_home_config(&self, text: &str) {
        fs::write(self.home.nook_dir().join("nook.toml"), text).expect("the file is written");
    }

    /// `nook` with `args`, in the repository.
    fn nook(&self, args: &[&str]) -> Output {
        self.home
            .command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(self.repo.path())
            .output()
            .expect("nook should run")
    }

    /// The first task, as `nook status --json` shows it.
    fn status(&self) -> Value {
        let output = self.nook(&["status", "1", "--json"]);
        let json: Value = serde_json::from_slice(&output.stdout).expect("the output is JSON");
        json["task"].clone()
    }

    fn store(&self) -> EventStore {
        let project = "app".parse().expect("the name is valid");
        EventStore::open(&NookDir::new(self.home.nook_dir()), &project)
            .expect("the store should open")
    }

    fn tasks(&self) -> Vec<Task> {
        self.store().tasks().expect("the tasks should be read")
    }

    /// The configuration that was recorded for the first task.
    fn recorded_config(&self) -> ConfigRecorded {
        let id = TaskId::new(1).expect("1 is a task ID");
        let events = self.store().events(id).expect("the events should be read");
        let mut configs = events.into_iter().filter_map(|event| match event.event {
            Event::ConfigRecorded(config) => Some(config),
            _ => None,
        });
        let config = configs.next().expect("the configuration is recorded");
        assert_eq!(configs.next(), None, "it is recorded once");
        config
    }

    /// Starts a task whose agent is [`waiting`], and returns once it waits.
    fn start_waiting_task(&self) -> PathBuf {
        let output = self.nook(&["run", "a prompt"]);
        assert!(output.status.success(), "{}", stderr_of(&output));
        let worktree = self.home.nook_dir().join("worktrees/app/nook-1");
        wait_until(LONG, || {
            if worktree.join("ready").exists() {
                Ok(())
            } else {
                Err(self.tasks())
            }
        });
        worktree
    }

    fn wait_for_end(&self) -> TaskState {
        wait_until(LONG, || {
            let tasks = self.tasks();
            if tasks[0].state.is_finished() {
                Ok(tasks[0].state)
            } else {
                Err(tasks)
            }
        })
    }
}

fn changing() -> FakeAgent {
    FakeAgent::new().write("added", "x\n")
}

/// An agent that writes `ready` and then waits for the file `go`.
fn waiting() -> FakeAgent {
    FakeAgent::new()
        .write("ready", "")
        .step(Step::WaitForFile(PathBuf::from("go")))
}

fn gate(name: &str, command: &str) -> String {
    format!("[[gate]]\nname = \"{name}\"\ncommand = \"{command}\"\n")
}

#[test]
fn a_repository_without_a_nook_toml_uses_the_agent_and_the_gate_for_every_project() {
    let fixture = Fixture::new(&changing());
    let _stop = StopDaemon(&fixture.home);
    let env = "[env]\nAPI_KEY = \"hunter2\"\n";
    let gate = gate("key", "test $API_KEY = hunter2");
    fixture.write_home_config(&format!("{}{gate}{env}", fixture.agent_entry()));

    let output = fixture.nook(&["run", "a prompt", "--wait"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr_of(&output));
    let status = fixture.status();
    assert_eq!(status["state"], "passed");
    assert_eq!(status["checks"][0]["name"], "key");
    let config = fixture.recorded_config();
    assert_eq!(config.config_commit, fixture.repo.head());
    assert_eq!(config.agents[0].name, "fake");
    assert_eq!(config.agents[0].file, ConfigFile::Home);
    assert_eq!(config.gates[0].name, "key");
    assert_eq!(config.gates[0].file, ConfigFile::Home);
    assert_eq!(config.env, ["API_KEY"]);
}

#[test]
fn the_gates_of_the_project_replace_those_for_every_project() {
    let fixture = Fixture::new(&changing());
    let _stop = StopDaemon(&fixture.home);
    fixture.write_home_config(&format!(
        "{}{}",
        fixture.agent_entry(),
        gate("home", "exit 1")
    ));
    fixture.repo.write_nook_toml(&gate("project", "true"));
    fixture.repo.commit("add nook.toml");

    let output = fixture.nook(&["run", "a prompt", "--wait"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr_of(&output));
    let config = fixture.recorded_config();
    assert_eq!(config.agents[0].file, ConfigFile::Home);
    assert_eq!(config.gates.len(), 1);
    assert_eq!(config.gates[0].name, "project");
    assert_eq!(config.gates[0].file, ConfigFile::Project);
}

#[test]
fn the_forbidden_commands_of_both_files_are_recorded_with_the_task() {
    let fixture = Fixture::new(&changing());
    let _stop = StopDaemon(&fixture.home);
    let rule = |command| format!("[[forbid]]\ncommands = [\"{command}\"]\nreason = \"r\"\n");
    fixture.write_home_config(&format!(
        "{}{}{}[forbid_default]\ngh = false\n",
        fixture.agent_entry(),
        gate("test", "true"),
        rule("terraform apply *"),
    ));
    fixture.repo.write_nook_toml(&rule("npm publish"));
    fixture.repo.commit("add nook.toml");

    let output = fixture.nook(&["run", "a prompt", "--wait"]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr_of(&output));
    let forbid = fixture.recorded_config().forbid;
    let is_forbidden = |line: &str| {
        let decision = forbid.check(line, &BTreeMap::new());
        matches!(decision, Decision::Forbidden(_))
    };
    for line in ["git push", "nook run", "terraform apply", "npm publish"] {
        assert!(is_forbidden(line), "{line}");
    }
    assert!(!is_forbidden("gh pr merge"));
}

#[test]
fn a_task_without_a_gate_needs_review() {
    let fixture = Fixture::new(&changing());
    let _stop = StopDaemon(&fixture.home);
    fixture.write_home_config(&fixture.agent_entry());

    let output = fixture.nook(&["run", "a prompt", "--wait"]);

    let detail =
        "nothing was checked, because neither nook.toml nor ~/.nook/nook.toml has a [[gate]]";
    assert_eq!(output.status.code(), Some(6), "{}", stderr_of(&output));
    let stdout = stdout_of(&output);
    assert!(
        stdout.ends_with(&format!("task 1 needs review: {detail}\n")),
        "{stdout}"
    );
    let status = fixture.status();
    assert_eq!(status["state"], "needs_review");
    assert_eq!(
        status["signals"],
        json!([{ "kind": "no_gate", "detail": detail }])
    );
}

#[test]
fn a_change_while_the_agent_runs_does_not_reach_the_task() {
    let fixture = Fixture::new(&waiting());
    let _stop = StopDaemon(&fixture.home);
    let agent = fixture.agent_entry();
    fixture.write_home_config(&format!("{agent}{}", gate("before", "true")));
    let worktree = fixture.start_waiting_task();

    fixture.write_home_config(&format!("{agent}{}", gate("after", "exit 1")));
    fs::write(worktree.join("go"), "").expect("the agent should go on");

    assert_eq!(fixture.wait_for_end(), TaskState::Passed);
    let checks = fixture.status()["checks"].clone();
    assert_eq!(checks.as_array().map(Vec::len), Some(1), "{checks}");
    assert_eq!(checks[0]["name"], "before");
    assert_eq!(fixture.recorded_config().gates[0].name, "before");
}

#[test]
fn without_an_agent_no_task_is_created_and_the_error_says_where_to_add_one() {
    let fixture = Fixture::new(&changing());
    let _stop = StopDaemon(&fixture.home);
    fixture.write_home_config(&gate("test", "true"));

    let output = fixture.nook(&["run", "a prompt", "--wait"]);

    assert!(!output.status.success());
    let stderr = stderr_of(&output);
    assert!(
        stderr.contains("add an [[agent]] to ~/.nook/nook.toml"),
        "{stderr}"
    );
    assert!(
        stderr.contains("to the nook.toml of this repository"),
        "{stderr}"
    );
    assert_eq!(fixture.tasks(), []);
}

#[test]
fn a_broken_file_is_named_and_a_task_that_runs_goes_on() {
    let fixture = Fixture::new(&waiting());
    let _stop = StopDaemon(&fixture.home);
    fixture.write_home_config(&format!(
        "{}{}",
        fixture.agent_entry(),
        gate("test", "true")
    ));
    let worktree = fixture.start_waiting_task();

    fixture.write_home_config("[[gate]]\nname = \"test\"\n");
    let output = fixture.nook(&["run", "another prompt"]);

    assert!(!output.status.success());
    let stderr = stderr_of(&output);
    assert!(
        stderr.contains("~/.nook/nook.toml is not valid:\ngate[0].command: is required"),
        "{stderr}"
    );
    assert_eq!(fixture.tasks().len(), 1);
    fs::write(worktree.join("go"), "").expect("the agent should go on");
    assert_eq!(fixture.wait_for_end(), TaskState::Passed);
}
