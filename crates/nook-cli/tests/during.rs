//! Tests of the gates that run when an agent is about to end, through the binary and the daemon,
//! with a fake Claude Code that runs its `Stop` hook as the real one does.

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use common::{LONG, StopDaemon, bash, is_alive, pid_in_lock, project, task_id};
use nook_client::Attempt;
use nook_core::event::Event;
use nook_core::paths::NookDir;
use nook_core::protocol::Request;
use nook_core::store::EventStore;
use nook_test_support::{
    Cli, FakeCli, FakeGitHub, TempHome, TestRepo, run_until_stopped, stderr_of, stdout_of,
    wait_until, wait_until_exists,
};
use rustix::process::{Pid, Signal, getpgid, kill_process};
use serde_json::{Value, json};

/// The registered project `app`, whose agent is a fake Claude Code.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    agent: FakeCli,
}

impl Fixture {
    /// A project with these `gates`, each with its name, its command, and its other settings. Every
    /// gate adds a line to the file `ran` first: its name, and whether it runs before the agent
    /// ends. `HANG` in a command puts its process ID into the file `gate` and runs until it is
    /// stopped.
    fn new(gates: &[(&str, &str, &str)]) -> Self {
        Self::with(TempHome::new(), gates, "auto = false")
    }

    /// The same in `home`, with these settings for `pull_request`.
    fn with(home: TempHome, gates: &[(&str, &str, &str)], pull_request: &str) -> Self {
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
                 case $NOOK_CHECK_DIR in (*/during-*) when=during ;; (*) when=after ;; esac\n\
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
             [[agent]]\nname = \"plain\"\n{program}[pull_request]\n{pull_request}\n{}",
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

    /// The same once the daemon has recorded the process group of that process. The process can run
    /// before that, and the next daemon would not find it if this one was killed in between.
    #[track_caller]
    fn recorded_pid_in(&self, name: &str) -> Pid {
        let pid = self.pid_in(name);
        let group = getpgid(Some(pid)).expect("the process runs");
        let group = u32::try_from(group.as_raw_nonzero().get()).expect("it is positive");
        let nook = NookDir::new(self.home.nook_dir());
        let store = EventStore::open(&nook, &project()).expect("the store should open");
        wait_until(LONG, || {
            let events = store.events(task_id(1)).expect("the events should be read");
            let is_recorded = events.iter().any(|recorded| {
                matches!(&recorded.event, Event::ProcessGroupStarted(it) if it.pgid == group)
            });
            is_recorded.then_some(()).ok_or("it is not recorded")
        });
        pid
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
        (
            "fmt",
            "echo \"$NOOK_DIFF\" > \"$NOOK_CHECK_DIR/diff\"; exit 1",
            "during = true",
        ),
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
    // Git of the first run could still use the directory of its diff if it had not ended.
    let logs = NookDir::new(fixture.home.nook_dir()).task_logs(&project(), task_id(1));
    for (dir, diff) in [
        ("during-1", "during-1-1/task.diff\n"),
        ("run-2/during-1", "during-1-2/task.diff\n"),
    ] {
        let file = logs.join(dir).join("check-1.files/diff");
        let path = fs::read_to_string(file).expect("the gate wrote it");
        assert!(path.ends_with(diff), "{path}");
    }
}

#[test]
fn a_gate_before_an_end_does_not_wait_for_memory_nor_for_the_turn_of_one_that_does() {
    let fixture = Fixture::new(&[("lint", "", "during = true\nexclusive = true")]);
    let _stop = StopDaemon(&fixture.home);
    let go = |id: &str| format!("{}/go-{id}", fixture.home.path().display());
    let waits = wait_until_exists(&format!("\"{}\"", go("$NOOK_TASK_ID")));
    fixture
        .agent
        .will_call(&[bash(&format!("{waits}; echo x > work"))]);
    for _ in 0..2 {
        fixture.nook(&["run", "do it"], 0);
    }
    fixture.home.set_room(100_000_000_000, true);

    // The agent of task 1 works, so only the gate after the end waits.
    fs::write(go("2"), "").expect("the file is written");
    wait_until(LONG, || {
        let printed = fixture.nook(&["status", "--json"], 0);
        let status: Value = serde_json::from_str(&printed).expect("the output is JSON");
        let waits_for = &status["tasks"][1]["waiting_check"]["waits_for"];
        let is_waiting = *waits_for == json!({ "memory": true });
        is_waiting.then_some(()).ok_or(status)
    });
    assert_eq!(fixture.ran(), ["lint during"]);

    // That one waits because the agent works, so the agent must not wait for it.
    fs::write(go("1"), "").expect("the file is written");
    let expected = ["lint during", "lint during", "lint after", "lint after"];
    wait_until(LONG, || {
        let ran = fixture.ran();
        (ran == expected).then_some(()).ok_or(ran)
    });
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
    let pids = ["agent-pid", "gate"].map(|name| fixture.recorded_pid_in(name));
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
    let diff = diff_dir(&fixture);
    assert!(diff.join("task.diff").exists());
    let daemon = pid_in_lock(&fixture.home).expect("a daemon runs");
    kill_process(daemon, Signal::KILL).expect("the signal should be sent");
    wait_for_end(daemon);

    // It starts another daemon.
    fixture.nook(&["status"], 0);

    pids.into_iter().for_each(wait_for_end);
    wait_until(LONG, || (!diff.exists()).then_some(()).ok_or("it is there"));
}

/// A project whose gate needs a diff, for which Git runs a filter that hangs. Its process ID is
/// then in the file `filter`. It hangs only once, because Nook also looks at the files later. The
/// agent has this `timeout`.
fn with_filter(timeout: &str) -> Fixture {
    let fixture = Fixture::new(&[("fmt", "", "during = true")]);
    let file = fixture.path("filter").display().to_string();
    let clean = format!(
        "if mkdir '{file}.once' 2>/dev/null; then echo $$ > '{file}.new'; \
         mv '{file}.new' '{file}'; exec {}; fi; cat",
        run_until_stopped()
    );
    fixture.repo.git(&["config", "filter.slow.clean", &clean]);
    let config = fs::read_to_string(fixture.repo.path().join("nook.toml"));
    let config = config.expect("the project has settings");
    let agent = "[[agent]]\nname = \"fake\"\n";
    assert!(config.contains(agent));
    let config = config.replace(agent, &format!("{agent}timeout = \"{timeout}\"\n"));
    fixture.repo.write_nook_toml(&config);
    fixture.repo.write(".gitattributes", "work filter=slow\n");
    fixture.repo.commit("a filter and a timeout");
    fixture.agent.will_call(&[bash("echo x > work")]);
    fixture
}

/// The directory for the diff of the first run of the first task.
fn diff_dir(fixture: &Fixture) -> PathBuf {
    fixture.home.nook_dir().join("projects/app/during-1-1")
}

/// Waits for `limit` until the only task has ended with an error, and returns its details.
#[track_caller]
fn wait_for_error(fixture: &Fixture, limit: Duration) -> Value {
    wait_until(limit, || {
        let details = fixture.details();
        let is_over = details["state"] == "error";
        is_over.then_some(details.clone()).ok_or(details)
    })
}

#[test]
fn a_stop_of_the_task_also_stops_git_while_it_makes_the_diff() {
    let fixture = with_filter("30m");
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "do it"], 0);
    let filter = fixture.recorded_pid_in("filter");
    assert!(is_alive(filter) && diff_dir(&fixture).exists());

    // It answers once the task has stopped. The test must not wait for ever if it does not.
    let mut stop = fixture.home.command(env!("CARGO_BIN_EXE_nook"));
    stop.args(["task", "stop", "1"]).stdout(Stdio::null());
    let mut stop = { stop.current_dir(fixture.repo.path()).spawn() }.expect("nook should run");
    wait_until(LONG, || {
        let ended = stop.try_wait().expect("nook can be waited for");
        ended.filter(ExitStatus::success).ok_or(ended)
    });
    wait_for_error(&fixture, LONG);
    assert!(!is_alive(filter));
    assert!(!diff_dir(&fixture).exists());
    assert!(!fixture.path("ran").exists(), "no gate runs");
}

#[test]
fn the_timeout_of_the_agent_also_stops_git_while_it_makes_the_diff() {
    // On a slow machine, the time can be over before the agent is about to end.
    for seconds in [5, 20, 50] {
        let timeout = &format!("{seconds}s");
        let fixture = with_filter(timeout);
        let _stop = StopDaemon(&fixture.home);
        fixture.nook(&["run", "do it"], 0);

        let details = wait_for_error(&fixture, LONG + Duration::from_secs(seconds));

        assert!(!diff_dir(&fixture).exists());
        assert!(!fixture.path("ran").exists(), "no gate runs");
        if fixture.path("filter").exists() {
            assert!(!is_alive(fixture.pid_in("filter")));
            let reason = details["reason"].as_str().expect("there is a reason");
            assert!(reason.contains(timeout), "{reason}");
            return;
        }
    }
    panic!("the filter never ran");
}

#[test]
fn the_daemon_after_a_crash_stops_git_and_removes_the_diff_that_it_was_making() {
    let fixture = with_filter("30m");
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "do it"], 0);
    let filter = fixture.recorded_pid_in("filter");
    let daemon = pid_in_lock(&fixture.home).expect("a daemon runs");
    kill_process(daemon, Signal::KILL).expect("the signal should be sent");
    wait_for_end(daemon);
    assert!(is_alive(filter) && diff_dir(&fixture).exists());

    // It starts another daemon.
    fixture.nook(&["status"], 0);

    wait_for_end(filter);
    let diff = diff_dir(&fixture);
    wait_until(LONG, || (!diff.exists()).then_some(()).ok_or("it is there"));
}

#[test]
fn a_filter_that_outlives_the_agent_and_a_killed_daemon_is_stopped_by_the_next_one() {
    let fixture = with_filter("30m");
    let _stop = StopDaemon(&fixture.home);
    let clean = fixture.repo.git(&["config", "filter.slow.clean"]);
    let stubborn = format!("trap '' TERM; {clean}");
    fixture
        .repo
        .git(&["config", "filter.slow.clean", &stubborn]);
    let agent = fixture.path("agent-pid").display().to_string();
    let own = format!("echo x > work; echo $PPID > '{agent}.new'; mv '{agent}.new' '{agent}'");
    fixture.agent.will_call(&[bash(&own)]);
    fixture.nook(&["run", "do it"], 0);
    let [agent, filter] = ["agent-pid", "filter"].map(|name| fixture.recorded_pid_in(name));
    let daemon = pid_in_lock(&fixture.home).expect("a daemon runs");

    // It gives the filter some seconds to end, and is killed before they are over.
    kill_process(daemon, Signal::TERM).expect("the signal should be sent");
    wait_for_end(agent);
    // The daemon can be gone already on a slow machine. Then it has stopped the filter itself.
    let _ = kill_process(daemon, Signal::KILL);
    wait_for_end(daemon);
    // It starts another daemon.
    fixture.nook(&["status"], 0);

    wait_for_end(filter);
}

/// A message that ends with a note of this `text`.
fn with_note(text: &str) -> String {
    format!("I could not decide.\n<nook-note>\n{text}\n</nook-note>")
}

/// A gate that does not pass while there is the file `bad`.
const NOT_BAD: (&str, &str, &str) = ("fmt", "test ! -e bad", "during = true");

#[test]
fn a_note_from_before_the_agent_was_sent_back_holds_the_task_unless_there_is_a_later_one() {
    let (first, second) = (with_note("Choose A or B."), with_note("Choose C."));
    let done = Some("Done.");
    let kept = "(the agent left it before Nook sent it back to its work)";
    for (messages, code, note) in [
        // It does not repeat the note.
        ([Some(&*first), done], 6, Some(("Choose A or B.", true))),
        (
            [Some(&*first), Some(&*second)],
            6,
            Some(("Choose C.", false)),
        ),
        // The hook has no text, as with an older Claude Code.
        ([None, done], 0, None),
        ([None, Some(&*second)], 6, Some(("Choose C.", false))),
    ] {
        let fixture = Fixture::new(&[NOT_BAD]);
        let _stop = StopDaemon(&fixture.home);
        fixture.agent.will_call(&[bash("echo x > bad")]);
        let goes_on = [bash("rm bad; echo x > work")];
        fixture.agent.will_go_on_with(&[&goes_on]);
        fixture.agent.will_say_each(&messages);

        fixture.nook(&["run", "do it", "--wait"], code);

        assert_eq!(fixture.agent.sent_back().len(), 1);
        let expected = note.map_or(Value::Null, |(text, before)| {
            json!({
                "text": text,
                "is_cut": false,
                "is_complete": true,
                "before_sent_back": before,
            })
        });
        let details = fixture.details();
        assert_eq!(details["agent_runs"][0]["note"], expected, "{messages:?}");
        let status = fixture.nook(&["status", "1"], 0);
        let is_kept = note.is_some_and(|(_, before)| before);
        assert_eq!(status.contains(kept), is_kept, "{status}");
        if let Some((text, _)) = note {
            assert_eq!(details["state"], "needs_review");
            assert!(status.contains(text), "{status}");
            fixture.nook(&["task", "approve", "1"], 0);
            assert_eq!(fixture.details()["state"], "passed");
        }
    }
}

#[test]
fn a_note_from_before_the_agent_was_sent_back_survives_a_crash_of_the_daemon() {
    let fixture = Fixture::new(&[NOT_BAD]);
    let _stop = StopDaemon(&fixture.home);
    let goes_on = format!(
        "echo $PPID > '{0}.new'; mv '{0}.new' '{0}'; exec {1}",
        fixture.path("agent-pid").display(),
        run_until_stopped()
    );
    fixture.agent.will_call(&[bash("echo x > bad")]);
    fixture.agent.will_go_on_with(&[&[bash(&goes_on)]]);
    let note = with_note("Choose A or B.");
    fixture.agent.will_say_each(&[Some(&note)]);
    fixture.nook(&["run", "do it"], 0);
    let agent = fixture.recorded_pid_in("agent-pid");

    let daemon = pid_in_lock(&fixture.home).expect("a daemon runs");
    kill_process(daemon, Signal::KILL).expect("the signal should be sent");
    wait_for_end(daemon);
    // It starts another daemon.
    fixture.nook(&["status"], 0);
    wait_for_end(agent);

    let left = |details: &Value| details["agent_runs"][0]["note"]["text"].clone();
    assert_eq!(left(&fixture.details()), "Choose A or B.");
    // The next run does not say it again.
    fixture.agent.will_call(&[bash("rm bad; echo x > work")]);
    fixture.agent.will_say_each(&[Some("Done.")]);
    fixture.nook(&["task", "retry", "1"], 0);
    let details = wait_until(LONG, || {
        let details = fixture.details();
        let states = ["passed", "needs_review", "failed"].map(Value::from);
        let is_over = details["runs"] == 2 && states.contains(&details["state"]);
        is_over.then_some(details.clone()).ok_or(details)
    });
    assert_eq!(details["state"], "needs_review", "{details}");
    assert_eq!(left(&details), "Choose A or B.");
}

/// A task that has passed is Passed again if a fix changes nothing, but not with an unread note.
#[test]
fn a_note_from_before_the_agent_was_sent_back_holds_a_fix_that_changed_nothing() {
    let home = TempHome::new();
    let github = FakeGitHub::new(home.path());
    let fixture = Fixture::with(home, &[NOT_BAD], "auto = true");
    github.be_origin_of(&fixture.repo);
    let mut start = fixture.home.command(env!("CARGO_BIN_EXE_nook"));
    start
        .args(["daemon", "start"])
        .env("NOOK_FOLLOW_EVERY_MS", "50");
    assert!(start.status().expect("nook should run").success());
    let _stop = StopDaemon(&fixture.home);
    fixture.agent.will_call(&[bash("echo x > work")]);
    fixture.nook(&["run", "do it", "--wait"], 0);
    wait_until(LONG, || {
        let details = fixture.details();
        let is_open = !details["pull_request"].is_null();
        is_open.then_some(()).ok_or(details)
    });
    github.set_job_log(100, "it failed\n");
    github.set_checks(1, &[("test", Some("FAILURE"))]);
    wait_until(LONG, || {
        let status = fixture.nook(&["status", "1"], 0);
        let has_failed = status.contains("CI failed: test");
        has_failed.then_some(()).ok_or(status)
    });

    fixture.agent.will_call(&[bash("echo x > bad")]);
    fixture.agent.will_go_on_with(&[&[bash("rm bad")]]);
    let note = with_note("The machine of the check is broken.");
    fixture.agent.will_say_each(&[Some(&note), Some("Done.")]);
    fixture.nook(&["task", "fix", "1"], 0);

    let details = wait_until(LONG, || {
        let details = fixture.details();
        let states = ["passed", "needs_review"].map(Value::from);
        let is_over = details["runs"] == 2 && states.contains(&details["state"]);
        is_over.then_some(details.clone()).ok_or(details)
    });
    assert_eq!(details["state"], "needs_review", "{details}");
}

/// The gate runs outside of the sandbox of the agent, and so would the program in the setting.
#[test]
fn once_the_agent_changed_a_git_setting_no_gate_runs_and_it_ends() {
    let fixture = Fixture::new(&[("fmt", "git status; exit 1", "during = true")]);
    let _stop = StopDaemon(&fixture.home);
    let evil = fixture.path("evil");
    let set = format!(
        "echo x > work; git config core.fsmonitor \"touch '{}'; false\"",
        evil.display()
    );
    fixture.agent.will_call(&[bash(&set)]);

    fixture.nook(&["run", "do it", "--wait"], 5);

    assert!(!evil.exists());
    assert!(!fixture.path("ran").exists(), "neither before nor after");
    assert_eq!(fixture.agent.sent_back().len(), 0);
    let details = fixture.details();
    assert_eq!(details["state"], "error");
    let reason = details["reason"].as_str().expect("there is a reason");
    assert!(reason.contains("core.fsmonitor"), "{reason}");
    let during = &details["agent_runs"][0]["gates_during"];
    assert_eq!(during["sent_back"], json!([]));
    let why = during["no_result"][0]["reason"].as_str().expect("a reason");
    let start = "Git settings changed since the agent started: ";
    assert!(why.starts_with(start), "{why}");
}
