//! Tests of what happens between the start of a step and the record of its process group, through
//! the binary and the daemon. A trigger in the database makes the daemon stay there.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;

use common::{LONG, StopDaemon, bash, is_alive, pid_in_lock, project, task_id};
use nook_client::Attempt;
use nook_core::paths::NookDir;
use nook_core::protocol::Request;
use nook_core::store::EventStore;
use nook_test_support::{
    Cli, FakeCli, TempHome, TestRepo, child_processes, run_until_stopped, stderr_of, stdout_of,
    wait_until, wait_until_exists, write_executable,
};
use rusqlite::Connection;
use rustix::process::{Pid, Signal, kill_process};
use serde_json::Value;

/// What a trigger does so that the daemon does not go on.
const FOR_EVER: &str = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) \
                        SELECT count(*) FROM n";

/// What a trigger does so that the record fails as on a full disk.
const FAIL: &str = "SELECT RAISE(ABORT, 'database or disk is full')";

/// What has run once a task has passed. The gate runs before the agent ends and after that.
const PASSED: [&str; 4] = ["setup", "agent", "gate", "gate"];

/// The registered project `app`, each command of which adds its name to the file `ran`.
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
        let says = |name: &str| format!("echo {name} >> '{}'", home.path().join("ran").display());
        // In a trial, the setup waits so that the test can do something before the gate.
        let go = wait_until_exists(&format!("'{}'", home.path().join("go").display()));
        // The teardown goes on if there is this file.
        let stay = home.path().join("stay");
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\nkind = \"claude-code\"\ncommand = \"{}\"\n\
             args = [\"--print\", \"--\", \"{{prompt}}\"]\n\
             interactive_args = [\"--\", \"{{prompt}}\"]\n\
             [pull_request]\nauto = false\n\
             [worktree]\nsetup = '''{}\nif [ $NOOK_TASK_ID = 0 ]; then {go}; fi'''\n\
             teardown = '''{}\nif [ -e '{}' ]; then exec {}; fi'''\n\
             [[gate]]\nname = \"fmt\"\nduring = true\ncommand = '''{}'''\n",
            agent.path().display(),
            says("setup"),
            says("teardown"),
            stay.display(),
            run_until_stopped(),
            says("gate"),
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        agent.will_call(&[bash(&format!("echo x > work; {}", says("agent")))]);
        let fixture = Self { home, repo, agent };
        // The test needs the database before the first task.
        fixture.store();
        fixture
    }

    fn store(&self) -> EventStore {
        let nook = NookDir::new(self.home.nook_dir());
        EventStore::create(&nook, &project()).expect("the store should open")
    }

    fn database(&self) -> PathBuf {
        NookDir::new(self.home.nook_dir()).database(&project())
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(self.repo.path());
        command
    }

    /// Runs `nook` with `args`, which must exit with `code`, and returns what it printed.
    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> String {
        let output = self.command(args).output().expect("nook should run");
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        stdout_of(&output) + &stderr_of(&output)
    }

    /// Starts `nook` with `args`, whose answer does not come while the daemon does not go on.
    fn start(&self, args: &[&str]) -> Child {
        let mut command = self.command(args);
        command.stdout(Stdio::null()).stderr(Stdio::null());
        command.spawn().expect("nook should start")
    }

    /// The `task` of `nook status 1 --json`.
    #[track_caller]
    fn details(&self) -> Value {
        let printed = self.nook(&["status", "1", "--json"], 0);
        let mut json: Value = serde_json::from_str(&printed).expect("the output is JSON");
        json["task"].take()
    }

    /// The commands that have run, in order.
    fn ran(&self) -> Vec<String> {
        let ran = fs::read_to_string(self.home.path().join("ran")).unwrap_or_default();
        ran.lines().map(str::to_owned).collect()
    }

    /// Waits until the daemon has started a process for `command` and is `held`, kills the daemon,
    /// and checks that only the commands `before` have run. `client` is what asked for it.
    /// Then checks that the next daemon leaves none of the other processes.
    #[track_caller]
    fn crash(&self, held: &Held, command: &str, before: &[&str], client: Option<Child>) {
        let daemon = pid_in_lock(&self.home).expect("a daemon runs");
        let (waits, args) = wait_until(LONG, || {
            let ran = self.ran();
            assert!(ran.len() <= before.len(), "it did not wait: {ran:?}");
            held.process_of(daemon).ok_or("none waits")
        });
        assert!(args.contains(command), "it is for another step: {args}");
        let children = child_processes(daemon.as_raw_nonzero().get().unsigned_abs());

        // It could start another daemon.
        if let Some(mut client) = client {
            client.kill().expect("nook should be stopped");
            client.wait().expect("nook can be waited for");
        }
        kill_process(daemon, Signal::KILL).expect("the signal should be sent");
        wait_for_end(daemon);
        // Without any daemon.
        wait_for_end(waits);
        assert_eq!(self.ran(), before);

        let removed = held.database.execute_batch("DROP TRIGGER held");
        removed.expect("the trigger should go");
        // It starts another daemon.
        self.nook(&["status"], 0);
        for child in children {
            wait_for_end(Pid::from_raw(child.cast_signed()).expect("the ID is valid"));
        }
    }
}

/// Lets `database` do `what` when a process group is recorded and `when` is true.
fn at_record(database: &Connection, when: &str, what: &str) {
    let trigger = format!(
        "CREATE TRIGGER held BEFORE INSERT ON events \
         WHEN NEW.kind = 'process_group_started' AND ({when}) BEGIN {what}; END"
    );
    let created = database.execute_batch(&trigger);
    created.expect("the trigger should be created");
}

/// A database in which the record of one process group does something else.
struct Held {
    database: Connection,
    /// How many groups are recorded before that one.
    before: i32,
}

impl Held {
    /// The record in `database` after `more` other ones from now on does `what`.
    fn new(database: &Path, more: i32, what: &str) -> Self {
        let database = Connection::open(database).expect("the database should open");
        let before = groups(&database, "true") + more;
        let when = format!(
            "(SELECT count(*) FROM events WHERE kind = 'process_group_started') = {before}"
        );
        at_record(&database, &when, what);
        Self { database, before }
    }

    /// The process that `daemon` has started and now cannot record, with its arguments. Those of
    /// the steps before it are recorded.
    fn process_of(&self, daemon: Pid) -> Option<(Pid, String)> {
        // Asked first: an earlier step that is not recorded yet looks the same.
        if groups(&self.database, "true") != self.before {
            return None;
        }
        let mut ps = Command::new("ps");
        ps.args(["-A", "-ww", "-o", "pid=,ppid=,args="]);
        let output = ps.output().expect("ps should run");
        let printed = stdout_of(&output);
        let mut children = printed.lines().filter_map(|line| {
            let (pid, rest) = line.trim_start().split_once(' ')?;
            let (parent, args) = rest.trim_start().split_once(' ')?;
            let is_child = parent.parse() == Ok(daemon.as_raw_nonzero().get());
            (is_child && args.contains(" __launch "))
                .then_some((Pid::from_raw(pid.parse().ok()?)?, args.to_owned()))
        });
        children.find(|(pid, _)| {
            let is_it = format!("json_extract(data, '$.pgid') = {}", pid.as_raw_nonzero());
            groups(&self.database, &is_it) == 0
        })
    }
}

/// How many process groups are recorded in `database` for which `also` is true.
fn groups(database: &Connection, also: &str) -> i32 {
    let count =
        format!("SELECT count(*) FROM events WHERE kind = 'process_group_started' AND {also}");
    let count = database.query_row(&count, [], |row| row.get(0));
    count.expect("they are counted")
}

/// Waits until the process `pid` is gone.
#[track_caller]
fn wait_for_end(pid: Pid) {
    wait_until(LONG, || (!is_alive(pid)).then_some(()).ok_or("alive"));
}

/// Kills the daemon while it records the step after `more` other records of a new task, when the
/// commands `before` have run.
#[track_caller]
fn assert_never_runs(more: i32, command: &str, before: &[&str]) {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["daemon", "start"], 0);
    let held = Held::new(&fixture.database(), more, FOR_EVER);
    let command = command.replace("AGENT", &fixture.agent.path().display().to_string());

    let run = fixture.start(&["run", "do it"]);
    fixture.crash(&held, &command, before, Some(run));

    wait_until(LONG, || {
        let details = fixture.details();
        let ended = ["passed", "error"].map(Value::from);
        let is_over = ended.contains(&details["state"]);
        is_over.then_some(()).ok_or(details)
    });
}

#[test]
fn a_setup_that_is_not_recorded_does_not_run_after_a_crash() {
    assert_never_runs(0, "null /bin/sh -c echo setup", &[]);
}

#[test]
fn an_agent_that_is_not_recorded_does_not_run_after_a_crash() {
    assert_never_runs(1, "null AGENT", &["setup"]);
}

/// Git joins the process group of this step, so it does not run either.
#[test]
fn what_makes_the_diff_beside_the_agent_does_not_run_after_a_crash_if_it_is_not_recorded() {
    let leader = "null /bin/sh -c trap '' TERM; read -r line";
    assert_never_runs(2, leader, &["setup", "agent"]);
}

#[test]
fn a_gate_beside_the_agent_that_is_not_recorded_does_not_run_after_a_crash() {
    assert_never_runs(4, "null /bin/sh -c echo gate", &["setup", "agent"]);
}

#[test]
fn a_gate_that_is_not_recorded_does_not_run_after_a_crash() {
    let before = ["setup", "agent", "gate"];
    assert_never_runs(6, "null /bin/sh -c echo gate", &before);
}

#[test]
fn an_agent_on_a_terminal_that_is_not_recorded_does_not_run_after_a_crash() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "do it", "--wait"], 0);
    let held = Held::new(&fixture.database(), 0, FOR_EVER);
    let Ok(Attempt::Ready(mut connection)) =
        nook_client::attempt(NookDir::new(fixture.home.nook_dir()))
    else {
        panic!("the daemon should answer");
    };
    let asks = thread::spawn(move || {
        // The daemon does not live to answer.
        let _ = connection.request(&Request::StartConversation {
            project: project(),
            task: task_id(1),
        });
    });

    let command = format!("terminal {}", fixture.agent.path().display());
    fixture.crash(&held, &command, &PASSED, None);

    asks.join().expect("it does not panic");
    wait_until(LONG, || {
        let details = fixture.details();
        let is_over = details["state"] != "running";
        is_over.then_some(()).ok_or(details)
    });
}

#[test]
fn a_teardown_that_is_not_recorded_does_not_run_after_a_crash() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "do it", "--wait"], 0);
    let held = Held::new(&fixture.database(), 0, FOR_EVER);

    let clean = fixture.start(&["task", "clean", "1"]);
    let command = "null /bin/sh -c echo teardown";
    fixture.crash(&held, command, &PASSED, Some(clean));

    // It runs once the task is cleaned after all.
    fixture.nook(&["task", "clean", "1"], 0);
    assert_eq!(fixture.ran().last().expect("it ran"), "teardown");
}

/// Its task is over, so nothing else says that the daemon was still at it.
#[test]
fn a_teardown_that_runs_is_stopped_after_a_crash_and_runs_again_with_the_next_clean() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "do it", "--wait"], 0);
    let stay = fixture.home.path().join("stay");
    fs::write(&stay, "").expect("the file should be written");
    let mut clean = fixture.start(&["task", "clean", "1"]);
    let with_teardown = [&PASSED[..], &["teardown"]].concat();
    wait_until(LONG, || {
        let ran = fixture.ran();
        (ran == with_teardown).then_some(()).ok_or(ran)
    });
    let database = Connection::open(fixture.database()).expect("the database should open");
    let last = "SELECT json_extract(data, '$.pgid') FROM events \
                WHERE kind = 'process_group_started' ORDER BY seq DESC LIMIT 1";
    let teardown: i32 = database
        .query_row(last, [], |row| row.get(0))
        .expect("the teardown is recorded");
    let teardown = Pid::from_raw(teardown).expect("the ID is valid");

    // It could start another daemon.
    clean.kill().expect("nook should be stopped");
    clean.wait().expect("nook can be waited for");
    let daemon = pid_in_lock(&fixture.home).expect("a daemon runs");
    kill_process(daemon, Signal::KILL).expect("the signal should be sent");
    wait_for_end(daemon);
    assert!(is_alive(teardown));
    fixture.nook(&["status"], 0);

    wait_for_end(teardown);
    let details = fixture.details();
    assert_eq!(details["state"], "passed", "{details}");
    assert_eq!(fixture.ran(), with_teardown);
    fs::remove_file(stay).expect("the file should go");
    fixture.nook(&["task", "clean", "1"], 0);
    assert_eq!(fixture.ran(), [&with_teardown[..], &["teardown"]].concat());
}

#[test]
fn a_gate_of_a_trial_that_is_not_recorded_does_not_run_after_a_crash() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["daemon", "start"], 0);
    let trials = fixture.home.nook_dir().join("trials");
    let trial = fixture.start(&["init", "--try"]);
    wait_until(LONG, || {
        let ran = fixture.ran();
        (ran == ["setup"]).then_some(()).ok_or(ran)
    });
    let database = NookDir::new(trials.join("app")).database(&project());
    let held = Held::new(&database, 0, FOR_EVER);
    fs::write(fixture.home.path().join("go"), "").expect("the setup should go on");

    let command = "null /bin/sh -c echo gate";
    fixture.crash(&held, command, &["setup"], Some(trial));

    // The next daemon removes what the trial has made.
    wait_until(LONG, || (!database.exists()).then_some(()).ok_or("there"));
}

/// The system loads such a library into each program that it does not protect, so `nook` could not
/// start before the setup has built it.
///
/// Git and the shells that nook starts need the protection of macOS for that. On a computer without
/// it, such as those of GitHub, not even they start, so there is nothing to test.
#[test]
fn a_library_that_the_setup_has_yet_to_build_is_not_loaded_into_nook() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    let repo = TestRepo::init(home.path().join("repo"));
    repo.set_user();
    let library = home.path().join("library");
    let protected = Command::new("/usr/bin/true")
        .env("DYLD_INSERT_LIBRARIES", &library)
        .status();
    if !protected.expect("`true` should be there").success() {
        println!("nothing is protected here");
        return;
    }
    let ran = home.path().join("ran");
    let says = |name: &str| format!("echo $NAMED {name} >> '{}'", ran.display());
    repo.write_nook_toml(&format!(
        "[env]\nDYLD_INSERT_LIBRARIES = \"{0}\"\nLD_PRELOAD = \"{0}\"\nNAMED = \"the\"\n\
         [[agent]]\nname = \"sh\"\ncommand = \"/bin/sh\"\n\
         args = [\"-c\", \"{1}; echo x > work\", \"{{prompt}}\"]\n\
         [worktree]\nsetup = \"{2}\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"{3}\"\n",
        library.display(),
        says("agent"),
        says("setup"),
        says("gate"),
    ));
    repo.commit("initial commit");
    home.register_project("app", repo.path());

    let mut run = home.command(env!("CARGO_BIN_EXE_nook"));
    run.args(["run", "do it", "--wait"])
        .current_dir(repo.path());
    let output = run.output().expect("nook should run");

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let ran = fs::read_to_string(ran).expect("the commands ran");
    assert_eq!(ran, "the setup\nthe agent\nthe gate\n");
}

/// As an update, a rollback, or `brew upgrade` does while the daemon runs.
#[test]
fn steps_start_also_once_the_program_of_the_daemon_was_replaced_or_deleted() {
    for is_deleted in [true, false] {
        let fixture = Fixture::new();
        let _stop = StopDaemon(&fixture.home);
        let place = fixture.home.path().join("nook");
        // A file of its own and no link of `OwnNook`, so that nothing is left of it once it is deleted.
        // Another process writes it, because Linux runs none that a child of another test may still
        // hold open.
        let mut install = fixture.home.command("install");
        install.args(["-m", "755", env!("CARGO_BIN_EXE_nook")]);
        let placed = install.arg(&place).status();
        assert!(placed.expect("install should run").success());
        // It starts the daemon.
        let mut status = fixture.home.command(&place);
        let status = status.arg("status").current_dir(fixture.repo.path());
        let status = status.output().expect("nook should run");
        assert!(status.status.success(), "{status:?}");

        fs::remove_file(&place).expect("it is there");
        if !is_deleted {
            write_executable(&place, "#!/bin/sh\nexit 1\n");
        }
        fixture
            .start(&["run", "do it", "--wait"])
            .wait()
            .expect("nook ran");

        // What the agent does depends on its hook too, which is not a step.
        let ran = fixture.ran();
        let has_run = |step: &str| ran.iter().any(|it| it == step);
        assert!(has_run("setup") && has_run("gate"), "{}", fixture.details());
    }
}

#[test]
fn a_command_whose_process_group_cannot_be_recorded_does_not_run_and_the_task_says_why() {
    for (more, before) in [
        (0, &[][..]),
        (1, &["setup"]),
        (6, &["setup", "agent", "gate"]),
    ] {
        let fixture = Fixture::new();
        let _stop = StopDaemon(&fixture.home);
        Held::new(&fixture.database(), more, FAIL);

        fixture.nook(&["run", "do it", "--wait"], 5);

        assert_eq!(fixture.ran(), before);
        let details = fixture.details();
        assert_eq!(details["state"], "error");
        let reason = details["reason"].as_str().expect("there is a reason");
        assert!(reason.contains("database or disk is full"), "{reason}");
    }
}

/// Its group is recorded, so it is no danger. At worst, the next agent is told its text once more.
#[test]
fn an_agent_goes_on_if_it_cannot_be_recorded_that_it_runs() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let database = Connection::open(fixture.database()).expect("the database should open");
    let trigger = format!(
        "CREATE TRIGGER held BEFORE INSERT ON events \
         WHEN NEW.kind = 'agent_started' BEGIN {FAIL}; END"
    );
    let created = database.execute_batch(&trigger);
    created.expect("the trigger should be created");

    fixture.nook(&["run", "do it", "--wait"], 0);

    assert_eq!(fixture.ran(), PASSED);
}

#[test]
fn a_gate_beside_the_agent_that_cannot_be_recorded_does_not_run_and_the_details_say_why() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let beside = "json_extract(NEW.data, '$.beside') IS NOT NULL";
    let database = Connection::open(fixture.database()).expect("the database should open");
    at_record(&database, beside, FAIL);

    fixture.nook(&["run", "do it", "--wait"], 0);

    // The gate runs once, after the agent.
    assert_eq!(fixture.ran(), ["setup", "agent", "gate"]);
    let without = &fixture.details()["agent_runs"][0]["gates_during"]["no_result"][0];
    assert_eq!(without["gate"], "fmt");
    let reason = without["reason"].as_str().expect("there is a reason");
    assert!(reason.contains("database or disk is full"), "{reason}");
}
