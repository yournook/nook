//! Tests of `nook project stop` and `nook project start`, through the binary and the daemon.
//! They protect `docs/terminal-ui/projects.md#stopping`.

mod common;

use std::fs;
use std::process::Output;

use common::{LONG, StopDaemon, is_alive, pid_in_lock};
use nook_client::Attempt;
use nook_core::records::store::EventStore;
use nook_core::records::task::TaskState;
use nook_core::service::protocol::{Request, Response};
use nook_core::service::scheduler::{NewTask, Work};
use nook_core::system::paths::NookDir;
use nook_protocol::event::Event;
use nook_test_support::{
    TempHome, TestRepo, stderr_of, stdout_of, wait_until, wait_while_exists, write_executable,
};
use rustix::process::{Signal, kill_process};
use serde_json::{Value, json};

const REFUSAL: &str = "the project is stopped: the disk is full; `nook project start` starts it \
                       again";

/// What an agent or a gate runs that changes a hook of the repository.
const CHANGE_HOOK: &str = "hook=\"$(git rev-parse --git-common-dir)/hooks/pre-commit\"\n\
                           echo '#!/bin/sh' > \"$hook\"\nchmod +x \"$hook\"\n";

/// The projects `app` and `other`, with one slot each and the same agent, setup, and gates.
///
/// Each of them first adds a line to `log` in the home directory, such as `agent app/nook-1`.
/// Then it waits as long as there is a file such as `hold-agent-app`, and does what a file such
/// as `do-agent-app` says. The agent adds a line to a file in its worktree. The gate `first`
/// fails while there is a file `fail`, and `second` asks for review while there is `review`.
struct Fixture {
    home: TempHome,
    repos: [(&'static str, TestRepo); 2],
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let step = home.path().join("step.sh");
        let hold = wait_while_exists("\"$home/hold-$1-$project\"");
        write_executable(
            &step,
            &format!(
                "#!/bin/sh\nset -eu\nhome='{}'\nat=${{PWD#*/worktrees/}}\nproject=${{at%%/*}}\n\
                 echo \"$1 $at\" >> \"$home/log\"\n{hold}\n\
                 if [ -e \"$home/do-$1-$project\" ]; then . \"$home/do-$1-$project\"; fi\n\
                 case $1 in\n\
                 agent) echo x >> \"added-${{at##*/}}\" ;;\n\
                 first) test ! -e \"$home/fail\" ;;\n\
                 second) test ! -e \"$home/review\" ;;\n\
                 esac\n",
                home.path().display()
            ),
        );
        let step = step.display();
        let config = format!(
            "max_parallel = 1\n[pull_request]\nauto = false\n\
             [[agent]]\nname = \"fake\"\ncommand = \"{step}\"\nargs = [\"agent\"]\n\
             interactive_args = [\"talk\", \"{{prompt}}\"]\n\
             [worktree]\nsetup = \"'{step}' setup\"\n\
             [[gate]]\nname = \"first\"\ncommand = \"'{step}' first\"\nexclusive = true\n\
             [[gate]]\nname = \"second\"\ncommand = \"'{step}' second\"\nexclusive = true\n\
             on_fail = \"review\"\n"
        );
        let repos = ["app", "other"].map(|name| {
            let repo = TestRepo::init(home.path().join(name));
            repo.set_user();
            repo.git(&["config", "extensions.worktreeConfig", "true"]);
            repo.write_nook_toml(&config);
            repo.commit("initial commit");
            home.register_project(name, repo.path());
            (name, repo)
        });
        Self { home, repos }
    }

    /// Runs `nook` with `args` in the repository of `project`.
    fn output(&self, project: &str, args: &[&str]) -> Output {
        let (_, repo) = { self.repos.iter() }
            .find(|(name, _)| *name == project)
            .expect("there is such a project");
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        let output = command.args(args).current_dir(repo.path()).output();
        output.expect("nook should run")
    }

    /// What `nook` with `args` prints in `app`. It must succeed.
    #[track_caller]
    fn nook(&self, args: &[&str]) -> String {
        let output = self.output("app", args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        stdout_of(&output)
    }

    /// `nook` with `args` is refused in `app`, because the project is stopped.
    #[track_caller]
    fn refuses(&self, args: &[&str]) {
        let output = self.output("app", args);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert_eq!(stderr_of(&output), format!("Error: {REFUSAL}\n"));
    }

    /// The daemon refuses `request`, because the project is stopped.
    #[track_caller]
    fn refuses_request(&self, request: &Request) {
        let nook = NookDir::new(self.home.nook_dir());
        let Ok(Attempt::Ready(mut connection)) = nook_client::attempt(&nook) else {
            panic!("the daemon should answer");
        };
        match connection.request(request) {
            Ok(Response::Error { message, .. }) => assert_eq!(message, REFUSAL),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    fn put(&self, name: &str, text: &str) {
        fs::write(self.home.path().join(name), text).expect("the file should be written");
    }

    fn remove(&self, name: &str) {
        fs::remove_file(self.home.path().join(name)).expect("the file should be removed");
    }

    /// The lines of the log that begin with `start`, without it.
    fn log(&self, start: &str) -> Vec<String> {
        let log = fs::read_to_string(self.home.path().join("log")).unwrap_or_default();
        { log.lines() }
            .filter_map(|line| line.strip_prefix(start))
            .map(str::to_owned)
            .collect()
    }

    #[track_caller]
    fn wait_for_log(&self, line: &str) {
        wait_until(LONG, || {
            let log = self.log("");
            log.contains(&line.to_owned()).then_some(()).ok_or(log)
        });
    }

    /// What `nook status --json` prints for `project`.
    #[track_caller]
    fn status(&self, project: &str) -> Value {
        let output = self.output(project, &["status", "--json"]);
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).expect("the output is JSON")
    }

    #[track_caller]
    fn states(&self, project: &str) -> Vec<String> {
        let report = self.status(project);
        let tasks = report["tasks"].as_array().expect("there is a list");
        let states = tasks.iter().map(|task| task["state"].as_str());
        states
            .map(|state| state.expect("a string").to_owned())
            .collect()
    }

    /// The events of the task `id` of `app`.
    fn events(&self, id: &str) -> Vec<Event> {
        let nook = NookDir::new(self.home.nook_dir());
        let project = "app".parse().expect("the name is valid");
        let store = EventStore::open(&nook, &project).expect("the store should open");
        let events = store.events(id.parse().expect("it is an ID"));
        let events = events.expect("the events should be read").into_iter();
        events.map(|recorded| recorded.event).collect()
    }

    #[track_caller]
    fn wait_for(&self, project: &str, expected: &[&str]) {
        wait_until(LONG, || {
            let states = self.states(project);
            (states == expected).then_some(()).ok_or(states)
        });
    }

    #[track_caller]
    fn reason(&self, id: usize) -> String {
        let reason = &self.status("app")["tasks"][id - 1]["reason"];
        reason.as_str().expect("a string").to_owned()
    }

    /// Runs a task of `other` from its start to its end, which shows that its project goes on.
    /// It also gives a daemon that would wrongly start something in `app` the time to do it.
    #[track_caller]
    fn other_goes_on(&self) {
        let output = self.output("other", &["run", "--wait", "a prompt"]);
        assert!(output.status.success(), "{output:?}");
    }

    /// Queues or starts a task in `app`.
    #[track_caller]
    fn run(&self) {
        self.nook(&["run", "a prompt"]);
    }

    /// Runs a task in `app` until it has ended as `state`.
    #[track_caller]
    fn run_to(&self, state: &str) {
        self.output("app", &["run", "--wait", "a prompt"]);
        assert_eq!(self.states("app").last().map(String::as_str), Some(state));
    }

    /// Runs seven tasks in `app`, and returns the states in which they are then. Task 7 has the
    /// changes of task 6 from before its retry.
    #[track_caller]
    fn run_seven(&self) -> [&'static str; 7] {
        let [failed, review, passed] = ["failed", "needs_review", "passed"];
        self.put("fail", "");
        for _ in 1..=3 {
            self.run_to(failed);
        }
        self.remove("fail");
        self.put("review", "");
        for _ in 4..=5 {
            self.run_to(review);
        }
        self.remove("review");
        self.run_to(passed);
        self.nook(&["run", "--wait", "--after", "6", "a prompt"]);
        self.nook(&["task", "drop", "6"]);
        self.nook(&["task", "retry", "6"]);
        let states = [failed, failed, failed, review, review, passed, passed];
        self.wait_for("app", &states);
        states
    }

    /// Runs a task in `app` whose agent waits in the middle.
    #[track_caller]
    fn run_until_agent(&self, id: u64) {
        self.put("hold-agent-app", "");
        self.run();
        self.wait_for_log(&format!("agent app/nook-{id}"));
    }
}

#[test]
fn nothing_starts_in_a_stopped_project_and_afterwards_all_goes_on_in_its_order() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let mut states = fixture.run_seven();
    assert_eq!(fixture.status("app")["stop"], json!(null));
    assert!(!fixture.nook(&["status"]).contains("stop"));

    let said = fixture.nook(&["project", "stop", "--reason", " the disk\nis  full "]);

    assert_eq!(
        said,
        "stopped the project \"app\", `nook project start` starts it again\n"
    );
    let before = fixture.log("");
    let said = fixture.nook(&["run", "a prompt"]);
    assert_eq!(said, "queued task 8 on the branch nook/8\n");
    let said = fixture.nook(&["task", "retry", "1"]);
    assert_eq!(said, "queued task 1 for a retry\n");
    for id in [1, 8] {
        let reason = fixture.reason(id);
        assert!(reason.contains("the project is stopped"), "{reason}");
    }

    // The next daemon keeps to it, with the tasks that were queued and with new requests.
    fixture.nook(&["daemon", "stop"]);
    fixture.nook(&["task", "fix", "2"]);
    fixture.put(
        "plan.toml",
        "[[task]]\nprompt = \"a prompt\"\npriority = \"urgent\"\n",
    );
    fixture.nook(&["run", "--file", "../plan.toml"]);
    fixture.refuses(&["task", "recheck", "3"]);
    fixture.refuses(&["task", "update", "7"]);
    fixture.refuses(&["init", "--try"]);
    let project = || "app".parse().expect("the name is valid");
    fixture.refuses_request(&Request::StartConversation {
        project: project(),
        task: "6".parse().expect("it is an ID"),
    });
    fixture.refuses_request(&Request::Run(NewTask::new(
        project(),
        Work::Conversation(None),
    )));
    fixture.nook(&["task", "approve", "4"]);
    fixture.nook(&["task", "reject", "5", "--reason", "not wanted"]);
    fixture.nook(&["daemon", "stop"]);

    let shown = fixture.nook(&["status"]);
    let mut lines = shown.lines();
    assert_eq!(
        lines.next(),
        Some("the project is stopped: the disk is full")
    );
    let how = lines.next().expect("there is a second line");
    assert!(
        how.starts_with("stopped ") && how.ends_with(" ago, `nook project start` starts it again"),
        "{how}"
    );
    let stop = fixture.status("app")["stop"].take();
    assert_eq!(
        (&stop["by"], &stop["reason"]),
        (&json!("user"), &json!("the disk is full"))
    );
    fixture.other_goes_on();
    states[0] = "queued";
    states[1] = "queued";
    states[3] = "passed";
    states[4] = "failed";
    let states = [&states[..], &["queued", "queued"]].concat();
    assert_eq!(fixture.states("app"), states);
    let of_app = |log: Vec<String>| -> Vec<String> {
        { log.into_iter() }
            .filter(|line| line.contains(" app/"))
            .collect()
    };
    assert_eq!(of_app(fixture.log("")), of_app(before.clone()));

    assert_eq!(
        fixture.nook(&["project", "start"]),
        "started the project \"app\"\n"
    );

    let mut ended = states;
    for index in [0, 1, 7, 8] {
        ended[index] = "passed";
    }
    fixture.wait_for("app", &ended);
    let agents = fixture.log("agent app/");
    let earlier = before
        .iter()
        .filter(|line| line.starts_with("agent app/"))
        .count();
    // The urgent one, and then as they were asked for.
    assert_eq!(agents[earlier..], ["nook-9", "nook-8", "nook-1", "nook-2"]);
    fixture.nook(&["task", "recheck", "3"]);
    assert_eq!(fixture.status("app")["stop"], json!(null));
}

#[test]
fn a_task_that_runs_ends_its_step_and_waits_before_the_agent_and_each_gate() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let stop = |step: &str| {
        fixture.wait_for_log(&format!("{step} app/nook-1"));
        // The name works from everywhere.
        let output = fixture.output("other", &["project", "stop", "app"]);
        assert!(output.status.success(), "{output:?}");
        fixture.remove(&format!("hold-{step}-app"));
    };
    let start = || {
        let output = fixture.output("other", &["project", "start", "app"]);
        assert!(output.status.success(), "{output:?}");
    };
    for step in ["setup", "agent", "first"] {
        fixture.put(&format!("hold-{step}-app"), "");
    }
    fixture.run();

    stop("setup");
    fixture.other_goes_on();
    assert_eq!(fixture.states("app"), ["preparing"]);
    assert_eq!(fixture.log("agent app/"), [""; 0]);
    // The agent did not run yet, so it is not blamed for this.
    let hook = "../app/.git/hooks/pre-commit";
    let hook = fixture.repos[1].1.path().join(hook);
    write_executable(&hook, "#!/bin/sh\n");
    start();

    stop("agent");
    fixture.wait_for("app", &["verifying"]);
    // The gates are exclusive, and the one that waits for the start is not in their way.
    fixture.other_goes_on();
    assert_eq!(fixture.states("app"), ["verifying"]);
    assert_eq!(fixture.log("first app/"), [""; 0]);
    start();

    stop("first");
    fixture.other_goes_on();
    assert_eq!(fixture.states("app"), ["verifying"]);
    assert_eq!(fixture.log("second app/"), [""; 0]);
    start();

    fixture.wait_for("app", &["passed"]);
    for step in ["setup", "agent", "first", "second"] {
        assert_eq!(fixture.log(&format!("{step} app/")), ["nook-1"]);
    }
}

#[test]
fn with_now_the_tasks_that_run_are_interrupted_and_the_queued_ones_stay() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.put("hold-agent-other", "");
    fixture.output("other", &["run", "a prompt"]);
    fixture.wait_for_log("agent other/nook-1");
    fixture.run_until_agent(1);
    fixture.run();

    fixture.nook(&["project", "stop", "--now"]);

    // Read at once: the command returns only when the task has ended.
    assert_eq!(fixture.states("app"), ["error", "queued"]);
    assert_eq!(fixture.reason(1), "the agent was interrupted by the user");
    let stop = fixture.status("app")["stop"].take();
    assert_eq!(
        (&stop["by"], &stop["reason"]),
        (&json!("user"), &json!(null))
    );
    assert_eq!(fixture.states("other"), ["running"]);
    fixture.remove("hold-agent-other");
    fixture.wait_for("other", &["passed"]);
    assert_eq!(fixture.log("agent app/"), ["nook-1"]);

    // One that waits for the start is interrupted too.
    fixture.nook(&["project", "start"]);
    fixture.wait_for_log("agent app/nook-2");
    fixture.nook(&["project", "stop"]);
    fixture.remove("hold-agent-app");
    fixture.wait_for("app", &["error", "verifying"]);
    fixture.nook(&["project", "stop", "--now"]);
    assert_eq!(fixture.states("app"), ["error", "error"]);
    let reason = "the check \"first\" was interrupted by the user";
    assert_eq!(fixture.reason(2), reason);
    assert_eq!(fixture.log("first app/"), [""; 0]);

    // So is one that waits before its agent.
    fixture.nook(&["project", "start"]);
    fixture.put("hold-setup-app", "");
    fixture.run();
    fixture.wait_for_log("setup app/nook-3");
    fixture.nook(&["project", "stop"]);
    fixture.remove("hold-setup-app");
    fixture.other_goes_on();
    fixture.nook(&["project", "stop", "--now"]);
    assert_eq!(fixture.states("app"), ["error", "error", "error"]);
    assert_eq!(fixture.log("agent app/"), ["nook-1", "nook-2"]);
    let is_by_user = { fixture.events("3").into_iter() }
        .any(|event| matches!(event, Event::StateChanged(change) if change.interrupted));
    assert!(is_by_user, "it counts as interrupted by the user");
}

#[test]
fn an_agent_or_a_gate_that_changes_a_hook_stops_its_project_and_not_another_one() {
    for step in ["agent", "first"] {
        let fixture = Fixture::new();
        let _stop = StopDaemon(&fixture.home);
        fixture.put(&format!("do-{step}-app"), CHANGE_HOOK);
        fixture.run_until_agent(1);
        fixture.run();
        fixture.remove("hold-agent-app");

        fixture.wait_for("app", &["error", "queued"]);

        let stop = fixture.status("app")["stop"].take();
        assert_eq!(stop["by"], "nook", "{step}: {stop}");
        // Nobody sees the task ended and the project not yet stopped.
        let events = fixture.events("1");
        let changed = { events.iter() }.position(|it| matches!(it, Event::RefsChanged(_)));
        let ended = { events.iter() }.position(
            |it| matches!(it, Event::StateChanged(change) if change.to == TaskState::Error),
        );
        assert!(changed.is_some() && changed < ended, "{step}: {events:?}");
        let reason = stop["reason"].as_str().expect("there is a reason");
        assert!(
            reason.starts_with("while task 1 ran, hooks/pre-commit "),
            "{reason}"
        );
        fixture.other_goes_on();
        assert_eq!(fixture.status("other")["stop"], json!(null));
        assert_eq!(fixture.states("app"), ["error", "queued"]);

        // The reason stays until a person has started the project.
        let said = fixture.nook(&["project", "stop", "--reason", "mine"]);
        let already = format!("it was stopped already: nook stopped the project: {reason}\n");
        assert!(said.ends_with(&already), "{said}");
        fixture.remove(&format!("do-{step}-app"));
        fixture.nook(&["project", "start"]);
        fixture.wait_for("app", &["error", "passed"]);
        assert_eq!(fixture.status("app")["stop"], json!(null));
    }
}

#[test]
fn what_no_later_task_would_run_with_does_not_stop_the_project() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    for (script, state) in [
        ("git config --worktree core.fileMode false\n", "error"),
        ("git branch made\n", "needs_review"),
        ("exit 1\n", "error"),
    ] {
        fixture.put("do-agent-app", script);
        fixture.run_to(state);
        assert_eq!(fixture.status("app")["stop"], json!(null), "{script}");
    }
}

#[test]
fn a_hook_that_changed_before_a_crash_stops_the_project_too() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let changed = format!(
        "{CHANGE_HOOK}echo \"changed $at\" >> \"$home/log\"\n{}\n",
        wait_while_exists("\"$home/hold-end\"")
    );
    fixture.put("do-agent-app", &changed);
    fixture.put("hold-end", "");
    fixture.run();
    fixture.run();
    fixture.wait_for_log("changed app/nook-1");

    let pid = pid_in_lock(&fixture.home).expect("a daemon should run");
    kill_process(pid, Signal::KILL).expect("the daemon should be killed");
    wait_until(LONG, || (!is_alive(pid)).then_some(()).ok_or("it is alive"));

    // The next command starts another daemon.
    fixture.wait_for("app", &["error", "queued"]);
    assert_eq!(fixture.status("app")["stop"]["by"], "nook");
    fixture.other_goes_on();
    assert_eq!(fixture.log("agent app/"), ["nook-1"]);
}
