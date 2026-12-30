//! The sandbox of an agent (#321), with a fake one that a daemon started. What the sandbox does
//! is for the real one to show. The tests protect `docs/security-model.md#what-nook-protects`,
//! "The commands of Claude Code and of Codex can run in the sandbox of the agent."

mod common;

use std::fs;
use std::os::unix::fs::MetadataExt as _;

use common::{LONG, StopDaemon, bash, task_id};
use nook_client::Attempt;
use nook_core::records::store::EventStore;
use nook_core::records::task::{Task, TaskId, TaskState};
use nook_core::service::protocol::Request;
use nook_core::system::paths::NookDir;
use nook_test_support::{
    Cli, FakeCli, TempHome, TestRepo, stderr_of, stdout_of, wait_until, write_executable,
};
use serde_json::{Value, json};

/// The registered project `app`. Its agent `claude` has a sandbox, `open` has none, and the
/// settings of `leaky` let commands out of it. That of `home` would open the data of Nook. All
/// are the same fake Claude Code. `codex` is a fake Codex with a sandbox that reaches no host
/// and opens one directory.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    claude: FakeCli,
    codex: FakeCli,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let claude = FakeCli::write_to(&home.path().join("claude"), Cli::ClaudeCode);
        let codex = FakeCli::write_to(&home.path().join("codex"), Cli::Codex);
        let bin = home.path().join("bin");
        fs::create_dir(&bin).expect("the directory should be created");
        for program in ["bwrap", "socat"] {
            write_executable(&bin.join(program), "#!/bin/sh\n");
        }
        let path = std::env::var("PATH").expect("PATH is set");
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let agent = |name: &str, args: &str, sandbox: &str| {
            format!(
                "[[agent]]\nname = \"{name}\"\nkind = \"claude-code\"\ncommand = \"{}\"\n\
                 args = [{args}'--', '{{prompt}}']\ninteractive_args = ['--', '{{prompt}}']\n\
                 {sandbox}\n",
                claude.path().display()
            )
        };
        let on = "sandbox = true\nsandbox_hosts = [\"crates.io\", \"*.example.com\"]\n\
                  sandbox_write = [\"~/.cache/tool\"]\nsandbox_localhost = true";
        let leaks = r#"'--settings', '{"sandbox":{"excludedCommands":["docker"]}}', "#;
        let home_is_open = "sandbox = true\nsandbox_write = [\"~/.nook\"]";
        let agents = agent("claude", "", on)
            + &agent("open", "", "")
            + &agent("leaky", leaks, on)
            + &agent("home", "", home_is_open);
        repo.write_nook_toml(&format!(
            "{agents}[[agent]]\nname = \"codex\"\nkind = \"codex\"\ncommand = \"{}\"\n\
             args = ['exec', '--sandbox', 'workspace-write', '--', '{{prompt}}']\nsandbox = true\n\
             sandbox_write = ['~/.cache/tool']\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n[env]\nPATH = '{}:{path}'\n",
            codex.path().display(),
            bin.display()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self {
            home,
            repo,
            claude,
            codex,
        }
    }

    /// Runs a task with `agent`, which writes a file if it starts.
    fn run(&self, agent: &str) {
        for cli in [&self.claude, &self.codex] {
            cli.will_call(&[bash("echo done > work")]);
        }
        self.nook(&["run", "--wait", "--agent", agent, "do it"]);
    }

    fn nook(&self, args: &[&str]) -> String {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        let output = command.args(args).current_dir(self.repo.path()).output();
        let output = output.expect("nook should run");
        stdout_of(&output) + &stderr_of(&output)
    }

    fn task(&self, id: TaskId) -> Task {
        let nook = NookDir::new(self.home.nook_dir());
        let project = "app".parse().expect("the name is valid");
        let store = EventStore::open(&nook, &project).expect("the store should open");
        store.task(id).expect("the task is read")
    }

    /// Talks with the agent of task 1 until it ends.
    fn talk(&self) {
        self.claude.will_call(&[bash("echo more > work")]);
        let nook = NookDir::new(self.home.nook_dir());
        let Ok(Attempt::Ready(mut connection)) = nook_client::attempt(&nook) else {
            panic!("the daemon should answer");
        };
        let started = connection.request_task(&Request::StartConversation {
            project: "app".parse().expect("the name is valid"),
            task: task_id(1),
        });
        started.expect("the conversation should start");
        wait_until(LONG, || {
            let state = self.task(task_id(1)).state;
            state.is_finished().then_some(()).ok_or(state)
        });
    }

    /// The directory that the sandboxes open. It does not exist yet.
    fn cache(&self) -> String {
        let home = self.home.path().canonicalize().expect("the home exists");
        home.join(".cache/tool").display().to_string()
    }

    /// What the settings of a run say about the sandbox. `logs` is the directory of its logs,
    /// such as `1/run-2` for the second run of task 1.
    #[track_caller]
    fn sandbox(&self, logs: &str) -> Value {
        let file = format!("projects/app/logs/{logs}/agent.files/settings.json");
        let text = fs::read(self.home.nook_dir().join(file)).expect("the settings should be read");
        let mut settings: Value = serde_json::from_slice(&text).expect("they are JSON");
        settings["sandbox"].take()
    }
}

#[test]
fn an_agent_with_a_sandbox_gets_it_in_each_run_and_the_details_show_it() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let user = { fs::metadata(fixture.home.path()) }
        .expect("the home exists")
        .uid();
    let nook = { fixture.home.nook_dir().canonicalize() }.expect("the directory exists");
    let temporary = nook.join("tmp/app/1");
    let on = json!({
        "enabled": true,
        "failIfUnavailable": true,
        "allowUnsandboxedCommands": false,
        "autoAllowBashIfSandboxed": false,
        "filesystem": {
            "allowWrite": [fixture.cache(), temporary],
            "denyWrite": [temporary.join(".nook-task")],
            "allowRead": [nook.join("tmp/app/1.gitconfig")],
        },
        "network": {
            "allowedDomains": ["crates.io", "*.example.com"],
            "allowLocalBinding": true,
            "allowUnixSockets": [
                "/tmp/.s.PGSQL.5432",
                "/tmp/mysql.sock",
                format!("/tmp/claude-{user}"),
            ],
        },
    });

    fixture.run("claude");
    assert_eq!(fixture.task(task_id(1)).state, TaskState::Passed);
    assert_eq!(fixture.sandbox("1"), on);
    fixture.talk();
    assert_eq!(fixture.sandbox("1/run-2"), on);

    let status = fixture.nook(&["status", "1"]);
    for run in ["run 1", "run 2"] {
        let shown = format!(
            "added by Nook for the agent of {run}\n  a sandbox for its commands, which reach \
             only crates.io, *.example.com, localhost and can also write in ~/.cache/tool\n"
        );
        assert!(status.contains(&shown), "{status}");
    }
    let json: Value =
        serde_json::from_str(&fixture.nook(&["status", "1", "--json"])).expect("it is JSON");
    assert_eq!(
        json["task"]["agent_runs"][0]["added"]["sandbox"],
        json!({
            "hosts": ["crates.io", "*.example.com"],
            "write": ["~/.cache/tool"],
            "localhost": true,
        })
    );
}

/// Codex gets its sandbox in arguments, which the details list.
#[test]
fn codex_gets_its_sandbox_in_the_arguments_and_the_details_show_it() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    fixture.run("codex");

    let results = fixture.codex.results().expect("the agent ran");
    assert_eq!(results.len(), 1);
    let status = fixture.nook(&["status", "1"]);
    let shown = "a sandbox for its commands, which reach no host and can also write in \
                 ~/.cache/tool\n";
    assert!(status.contains(shown), "{status}");
    let json: Value =
        serde_json::from_str(&fixture.nook(&["status", "1", "--json"])).expect("it is JSON");
    let added = json["task"]["agent_runs"][0]["added"]["args"].to_string();
    let sandbox = json!([
        "--sandbox",
        "workspace-write",
        "-c",
        "sandbox_workspace_write.network_access=false",
        "-c",
        format!(
            "sandbox_workspace_write.writable_roots=[\"{}\"]",
            fixture.cache()
        ),
        "-c",
        "approval_policy=\"never\"",
    ]);
    let sandbox = sandbox.to_string();
    assert!(added.contains(sandbox.trim_matches(['[', ']'])), "{added}");
}

#[test]
fn an_agent_without_the_setting_has_no_sandbox_and_the_details_say_so() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    fixture.run("open");

    assert_eq!(fixture.task(task_id(1)).state, TaskState::Passed);
    assert_eq!(fixture.sandbox("1"), Value::Null);
    let status = fixture.nook(&["status", "1"]);
    let shown = "added by Nook for the agent\n  no sandbox\n";
    assert!(status.contains(shown), "{status}");
}

#[test]
fn an_agent_whose_settings_let_commands_out_of_the_sandbox_does_not_start() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    fixture.run("leaky");

    let task = fixture.task(task_id(1));
    assert_eq!(task.state, TaskState::Error);
    let reason = "the agent cannot start: `sandbox.excludedCommands` in its settings lets \
                  commands run outside of the sandbox";
    assert!(task.reason.starts_with(reason), "{}", task.reason);
    assert!(!task.worktree.join("work").exists());
}

#[test]
fn an_agent_whose_sandbox_would_open_the_data_of_nook_does_not_start() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    fixture.run("home");

    let task = fixture.task(task_id(1));
    assert_eq!(task.state, TaskState::Error);
    let reason = "the agent cannot start: `sandbox_write` of its [[agent]] has \"~/.nook\", which \
                  would let commands change ";
    assert!(task.reason.starts_with(reason), "{}", task.reason);
    assert!(!task.worktree.join("work").exists());
}
