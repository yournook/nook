//! Tests of the gates that run when an agent is about to end, through the binary and the daemon,
//! with a fake Claude Code that runs its `Stop` hook as the real one does.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{LONG, StopDaemon, bash, is_alive, pid_in_lock, project, task_id};
use nook_client::Attempt;
use nook_core::paths::NookDir;
use nook_core::protocol::Request;
use nook_test_support::{
    Cli, FakeCli, TempHome, TestRepo, run_until_stopped, stderr_of, stdout_of, wait_until,
};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};

/// The registered project `app`, whose agent is a fake Claude Code.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    agent: FakeCli,
}

impl Fixture {
    /// A project with these `gates`, each with its name, its command, and its other settings. Every
    /// gate adds a line to the file `ran` first: its name, and whether it runs before the agent ends,
    /// where there is no diff yet. `HANG` in a command puts its process ID into the file `gate` and
    /// runs until it is stopped.
    fn new(gates: &[(&str, &str, &str)]) -> Self {
        let home = TempHome::new();
        let agent = FakeCli::write_to(&home.path().join("agent"), Cli::ClaudeCode);
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let ran = home.path().join("ran");
        let file = home.path().join("gate").display().to_string();
        let hang = format!(
            "echo $$ > '{file}.new'; mv '{file}.new' '{file}'; exec {}",
            run_until_stopped()
        );
        let gates = gates.iter().map(|(name, command, settings)| {
            let command = command.replace("HANG", &hang);
            format!(
                "[[gate]]\nname = \"{name}\"\n{settings}\ncommand = '''\n\
                 if [ -z \"${{NOOK_DIFF+set}}\" ]; then when=during; else when=after; fi\n\
                 echo \"{name} $when\" >> '{}'\n{command}\n'''\n",
                ran.display()
            )
        });
        let program = format!(
            "command = \"{}\"\nargs = [\"--print\", \"--\", \"{{prompt}}\"]\n\
             interactive_args = [\"--\", \"{{prompt}}\"]\n",
            agent.path().display()
        );
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\nkind = \"claude-code\"\n{program}\
             [[agent]]\nname = \"plain\"\n{program}[pull_request]\nauto = false\n{}",
            gates.collect::<String>()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo, agent }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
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

    /// The lines that the gates wrote, in order.
    #[track_caller]
    fn ran(&self) -> Vec<String> {
        let ran = fs::read_to_string(self.path("ran")).expect("a gate has run");
        ran.lines().map(str::to_owned).collect()
    }

    /// The process whose ID a command has put into the file `name`.
    #[track_caller]
    fn pid_in(&self, name: &str) -> Pid {
        let text = wait_until(LONG, || fs::read_to_string(self.path(name)));
        let pid = text.trim().parse().ok().and_then(Pid::from_raw);
        pid.expect("it is the ID of a process")
    }

    /// Whether the settings that an agent got have a hook for its end. `files` is the directory of
    /// its files in that of the task.
    #[track_caller]
    fn has_hook(&self, files: &str) -> bool {
        let logs = NookDir::new(self.home.nook_dir()).task_logs(&project(), task_id(1));
        let settings = fs::read(logs.join(files).join("settings.json"));
        let settings: Value = serde_json::from_slice(&settings.expect("the agent got settings"))
            .expect("the settings are JSON");
        !settings["hooks"]["Stop"].is_null()
    }
}

/// Waits until the process `pid` is gone.
#[track_caller]
fn wait_for_end(pid: Pid) {
    wait_until(LONG, || (!is_alive(pid)).then_some(()).ok_or("alive"));
}

#[test]
fn an_agent_that_ends_with_a_broken_gate_is_told_fixes_it_and_ends() {
    let fixture = Fixture::new(&[
        ("fmt", "echo looked; test ! -e bad", "during = true"),
        ("lint", "", "during = true\nexclusive = true"),
        ("slow", "", ""),
    ]);
    let _stop = StopDaemon(&fixture.home);
    fixture.agent.will_call(&[bash("echo x > bad")]);
    // Nothing is committed, so the gates see the files as they are.
    fixture
        .agent
        .will_go_on_with(&[&[bash("rm bad; echo x > work")]]);

    fixture.nook(&["run", "do it", "--wait"], 0);

    let [told] = &fixture.agent.sent_back()[..] else {
        panic!("{:?}", fixture.agent.sent_back());
    };
    for part in [
        "You are not done yet.",
        "fmt",
        "\n> looked",
        "this is time 1.",
        "it runs all gates again",
    ] {
        assert!(told.contains(part), "{part:?} is not in {told}");
    }
    assert!(!told.contains("lint") && !told.contains("slow"), "{told}");
    // Every gate runs after the end, and nothing from before is used again.
    let expected = [
        "fmt during",
        "lint during",
        "fmt during",
        "lint during",
        "fmt after",
        "lint after",
        "slow after",
    ];
    assert_eq!(fixture.ran(), expected);
    let details = fixture.details();
    assert_eq!(details["state"], "passed");
    assert_eq!(details["runs"], 1);
    let checks = details["checks"].as_array().expect("there are checks");
    assert_eq!(checks.len(), 3, "{checks:?}");
    assert_eq!(
        details["agent_runs"][0]["gates_during"],
        json!({ "hears": "yes", "sent_back": [["fmt"]], "no_result": [] })
    );
    let status = fixture.nook(&["status", "1"], 0);
    let line = "\ngates before the agent ended\n  sent back once by fmt\n";
    assert!(status.contains(line), "{status}");
}

#[test]
fn an_agent_is_sent_back_at_most_three_times_in_a_run_and_the_checks_decide() {
    let fixture = Fixture::new(&[
        ("fmt", "exit 1", "during = true"),
        ("lint", "exit 1", "during = true"),
    ]);
    let _stop = StopDaemon(&fixture.home);
    fixture.agent.will_call(&[bash("echo x > work")]);

    fixture.nook(&["run", "do it", "--wait"], 4);

    let told = fixture.agent.sent_back();
    assert_eq!(told.len(), 3, "{told:?}");
    for (time, told) in (1..).zip(&told) {
        assert!(told.contains(&format!("this is time {time}.")), "{told}");
    }
    let mut expected = ["fmt during", "lint during"].repeat(3);
    expected.extend(["fmt after", "lint after"]);
    assert_eq!(fixture.ran(), expected);
    let details = fixture.details();
    let both = json!(["fmt", "lint"]);
    let sent_back = &details["agent_runs"][0]["gates_during"]["sent_back"];
    assert_eq!(*sent_back, json!([both, both, both]));

    // Another run has all of its times again.
    fixture.nook(&["task", "retry", "1"], 0);
    wait_until(LONG, || {
        let details = fixture.details();
        let is_over = details["runs"] == 2 && details["state"] == "failed";
        is_over.then_some(()).ok_or(details)
    });
    assert_eq!(fixture.agent.sent_back().len(), 3);
    assert_eq!(fixture.ran().len(), 2 * expected.len());
}

#[test]
fn without_such_a_gate_the_agent_gets_no_hook_and_the_details_say_nothing() {
    let fixture = Fixture::new(&[("fmt", "exit 1", "")]);
    let _stop = StopDaemon(&fixture.home);
    fixture.agent.will_call(&[bash("echo x > work")]);

    fixture.nook(&["run", "do it", "--wait"], 4);

    assert!(!fixture.has_hook("agent.files"));
    assert_eq!(fixture.ran(), ["fmt after"]);
    let details = fixture.details();
    assert_eq!(details["agent_runs"][0]["gates_during"], Value::Null);
    let status = fixture.nook(&["status", "1"], 0);
    assert!(!status.contains("gates before the agent"), "{status}");
}

#[test]
fn an_agent_that_cannot_be_told_ends_and_the_details_say_why() {
    let fixture = Fixture::new(&[("fmt", "", "during = true")]);
    let _stop = StopDaemon(&fixture.home);
    fixture.agent.will_call(&[bash("echo x > work")]);

    fixture.nook(&["run", "do it", "--wait", "--agent", "plain"], 0);

    assert_eq!(fixture.ran(), ["fmt after"]);
    let status = fixture.nook(&["status", "1"], 0);
    let line = "\n  gets no result of a gate before it ends, because it has no `kind`\n";
    assert!(status.contains(line), "{status}");
}

#[test]
fn an_agent_with_which_the_user_talks_is_not_sent_back_after_each_answer() {
    let fixture = Fixture::new(&[("fmt", "", "during = true")]);
    let _stop = StopDaemon(&fixture.home);
    fixture.agent.will_call(&[bash("echo x > work")]);
    fixture.nook(&["run", "do it", "--wait"], 0);
    assert!(fixture.has_hook("agent.files"));
    let before = fixture.ran().len();

    fixture.agent.will_call(&[bash("echo y > work")]);
    let nook = NookDir::new(fixture.home.nook_dir());
    let Ok(Attempt::Ready(mut connection)) = nook_client::attempt(&nook) else {
        panic!("the daemon should answer");
    };
    let started = connection.request_task(&Request::StartConversation {
        project: project(),
        task: task_id(1),
    });
    started.expect("the conversation should start");
    let details = wait_until(LONG, || {
        let details = fixture.details();
        let is_over = details["runs"] == 2 && details["state"] == "passed";
        is_over.then_some(details.clone()).ok_or(details)
    });

    assert!(!fixture.has_hook("run-2/agent.files"));
    assert_eq!(fixture.ran()[before..], ["fmt after"]);
    let expected = json!({ "hears": "conversation", "sent_back": [], "no_result": [] });
    assert_eq!(details["agent_runs"][1]["gates_during"], expected);
}

#[test]
fn a_gate_that_takes_too_long_is_stopped_and_the_agent_ends() {
    let fixture = Fixture::new(&[(
        "fmt",
        "if [ $when = during ]; then HANG; fi",
        "during = true\ntimeout = \"1s\"",
    )]);
    let _stop = StopDaemon(&fixture.home);
    fixture.agent.will_call(&[bash("echo x > work")]);

    fixture.nook(&["run", "do it", "--wait"], 0);

    assert_eq!(fixture.agent.sent_back().len(), 0);
    assert!(!is_alive(fixture.pid_in("gate")));
    assert_eq!(fixture.ran(), ["fmt during", "fmt after"]);
    // The agent is not told, so the user has to see it.
    let expected = json!([{ "gate": "fmt", "reason": "it did not finish in 1s" }]);
    let during = &fixture.details()["agent_runs"][0]["gates_during"];
    assert_eq!(during["no_result"], expected);
    let status = fixture.nook(&["status", "1"], 0);
    let line = "\n  never sent back by a gate. No result of fmt: it did not finish in 1s\n";
    assert!(status.contains(line), "{status}");
}

/// A task whose agent waits for a gate that hangs, with the processes of both.
fn waiting() -> (Fixture, [Pid; 2]) {
    let fixture = Fixture::new(&[("fmt", "HANG", "during = true")]);
    let agent = fixture.path("agent-pid");
    let own = format!(
        "echo $PPID > '{0}.new'; mv '{0}.new' '{0}'",
        agent.display()
    );
    fixture.agent.will_call(&[bash(&own)]);
    fixture.nook(&["run", "do it"], 0);
    let pids = [fixture.pid_in("agent-pid"), fixture.pid_in("gate")];
    assert!(pids.into_iter().all(is_alive));
    (fixture, pids)
}

#[test]
fn a_stop_of_the_task_also_stops_the_gate_that_runs_before_its_agent_ends() {
    let (fixture, pids) = waiting();
    let _stop = StopDaemon(&fixture.home);

    fixture.nook(&["task", "stop", "1"], 0);

    // Nothing of the task is left once it has stopped.
    wait_until(LONG, || {
        let details = fixture.details();
        let is_over = details["state"] == "error";
        is_over.then_some(()).ok_or(details)
    });
    assert!(!pids.into_iter().any(is_alive));
    assert_eq!(fixture.ran(), ["fmt during"]);
}

#[test]
fn an_end_of_the_daemon_leaves_neither_the_agent_nor_its_gate() {
    let (fixture, pids) = waiting();
    let daemon = pid_in_lock(&fixture.home).expect("a daemon runs");

    kill_process(daemon, Signal::TERM).expect("the signal should be sent");

    wait_for_end(daemon);
    assert!(!pids.into_iter().any(is_alive));

    // The signal that ended the gate says nothing about the work. This starts another daemon.
    let _stop = StopDaemon(&fixture.home);
    let during = &fixture.details()["agent_runs"][0]["gates_during"];
    let expected = json!({ "hears": "yes", "sent_back": [], "no_result": [] });
    assert_eq!(*during, expected);
}

#[test]
fn the_daemon_after_a_crash_stops_the_agent_and_its_gate() {
    let (fixture, pids) = waiting();
    let _stop = StopDaemon(&fixture.home);
    let daemon = pid_in_lock(&fixture.home).expect("a daemon runs");
    kill_process(daemon, Signal::KILL).expect("the signal should be sent");
    wait_for_end(daemon);

    // It starts another daemon.
    fixture.nook(&["status"], 0);

    pids.into_iter().for_each(wait_for_end);
}
