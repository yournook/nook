//! Tests of `~/.nook/nook.toml`, the settings for every project, through the
//! binary and the daemon that it starts.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use common::project::{FAKE, Project};
use nook_core::records::config::ConfigFile;
use nook_core::records::task::TaskState;
use nook_protocol::event::{ConfigRecorded, Event};
use nook_shell::Decision;
use nook_test_support::{FakeAgent, Step, TempHome, TestRepo, stdout_of};
use serde_json::json;

impl Project {
    /// The repository has no `nook.toml`.
    fn new(agent: &FakeAgent) -> Self {
        let home = TempHome::new();
        let _ = agent.write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write("README", "hi").commit("initial commit");
        home.register_project("app", repo.path());
        let env = Vec::new();
        Self { home, repo, env }
    }

    /// Writes the settings for every project, where `{home}` is the path of the home.
    fn write_home_config(&self, text: &str) {
        let text = text.replace("{home}", &self.home.path().display().to_string());
        self.put(".nook/nook.toml", &text);
    }

    /// The configuration that was recorded for the first task.
    fn recorded_config(&self) -> ConfigRecorded {
        let mut configs = self.events(1).into_iter().filter_map(|event| match event {
            Event::ConfigRecorded(config) => Some(config),
            _ => None,
        });
        let config = configs.next().expect("the configuration is recorded");
        assert_eq!(configs.next(), None, "it is recorded once");
        config
    }

    /// Starts a task whose agent is [`waiting`], and returns once it waits.
    fn start_waiting_task(&self) -> PathBuf {
        self.nook(&["run", "a prompt"], 0);
        self.wait_for_file(".nook/worktrees/app/nook-1/ready");
        self.worktree(1)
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
    let fixture = Project::new(&changing());
    let env = "[env]\nAPI_KEY = \"hunter2\"\n";
    let gate = gate("key", "test $API_KEY = hunter2");
    fixture.write_home_config(&format!("{FAKE}{gate}{env}"));

    fixture.nook(&["run", "a prompt", "--wait"], 0);
    let status = fixture.details(1);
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
    let fixture = Project::new(&changing());
    fixture.write_home_config(&format!("{}{}", FAKE, gate("home", "exit 1")));
    fixture.repo.write_nook_toml(&gate("project", "true"));
    fixture.repo.commit("add nook.toml");

    fixture.nook(&["run", "a prompt", "--wait"], 0);
    let config = fixture.recorded_config();
    assert_eq!(config.agents[0].file, ConfigFile::Home);
    assert_eq!(config.gates.len(), 1);
    assert_eq!(config.gates[0].name, "project");
    assert_eq!(config.gates[0].file, ConfigFile::Project);
}

#[test]
fn the_forbidden_commands_of_both_files_are_recorded_with_the_task() {
    let fixture = Project::new(&changing());
    let rule = |command| format!("[[forbid]]\ncommands = [\"{command}\"]\nreason = \"r\"\n");
    fixture.write_home_config(&format!(
        "{}{}{}[forbid_default]\ngh = false\n",
        FAKE,
        gate("test", "true"),
        rule("terraform apply *"),
    ));
    fixture.repo.write_nook_toml(&rule("npm publish"));
    fixture.repo.commit("add nook.toml");

    fixture.nook(&["run", "a prompt", "--wait"], 0);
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
    let fixture = Project::new(&changing());
    fixture.write_home_config(FAKE);

    let output = fixture.nook(&["run", "a prompt", "--wait"], 6);

    let detail =
        "nothing was checked, because neither nook.toml nor ~/.nook/nook.toml has a [[gate]]";
    let stdout = stdout_of(&output);
    assert!(
        stdout.ends_with(&format!("task 1 needs review: {detail}\n")),
        "{stdout}"
    );
    let status = fixture.details(1);
    assert_eq!(status["state"], "needs_review");
    assert_eq!(
        status["signals"],
        json!([{ "kind": "no_gate", "detail": detail }])
    );
}

#[test]
fn a_change_while_the_agent_runs_does_not_reach_the_task() {
    let fixture = Project::new(&waiting());
    let agent = FAKE;
    fixture.write_home_config(&format!("{agent}{}", gate("before", "true")));
    let worktree = fixture.start_waiting_task();

    fixture.write_home_config(&format!("{agent}{}", gate("after", "exit 1")));
    fs::write(worktree.join("go"), "").expect("the agent should go on");

    assert_eq!(fixture.wait_until_ended(1).state, TaskState::Passed);
    let checks = fixture.details(1)["checks"].clone();
    assert_eq!(checks.as_array().map(Vec::len), Some(1), "{checks}");
    assert_eq!(checks[0]["name"], "before");
    assert_eq!(fixture.recorded_config().gates[0].name, "before");
}

#[test]
fn without_an_agent_no_task_is_created_and_the_error_says_where_to_add_one() {
    let fixture = Project::new(&changing());
    fixture.write_home_config(&gate("test", "true"));

    let stderr = fixture.refused(&["run", "a prompt", "--wait"]);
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
    let fixture = Project::new(&waiting());
    fixture.write_home_config(&format!("{}{}", FAKE, gate("test", "true")));
    let worktree = fixture.start_waiting_task();

    fixture.write_home_config("[[gate]]\nname = \"test\"\n");
    let stderr = fixture.refused(&["run", "another prompt"]);
    assert!(
        stderr.contains("~/.nook/nook.toml is not valid:\ngate[0].command: is required"),
        "{stderr}"
    );
    assert_eq!(fixture.tasks().len(), 1);
    fs::write(worktree.join("go"), "").expect("the agent should go on");
    assert_eq!(fixture.wait_until_ended(1).state, TaskState::Passed);
}
