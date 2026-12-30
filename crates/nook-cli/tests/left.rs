//! Tests of what a step leaves running, through the binary and the daemon that it starts.

mod common;

use std::fs;
use std::process::{Command, id};

use common::{LONG, StopDaemon, is_alive, running_daemon};
use nook_test_support::{
    TempHome, Terminal, TerminalOptions, TestRepo, run_until_stopped, stderr_of, stdout_of,
    wait_until, wait_until_written, write_executable,
};
use rustix::process::Pid;
use serde_json::{Value, json};

/// The registered project `app`. Its agent runs `agent` and changes a file.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// `settings` comes after the agent in `nook.toml`. In it and in `agent`, `LEAVE <name>`
    /// leaves a process in a session of its own, with `left-by-<name>` in its command.
    fn new(agent: &str, settings: &str) -> Self {
        let home = TempHome::new();
        let leave = home.path().join("leave");
        // The process that stays writes the file itself, so that it is there under its
        // last command when the step ends. It ends when the file is gone, or with the test.
        let script = format!(
            "#!/bin/sh\n\
             perl -e 'use POSIX; setsid(); exec @ARGV' \
             perl -e 'open(F, q(>), $ARGV[0]); print F $$; close F; \
             sleep 1 while kill(0, {}) && -e $ARGV[0]' \
             \"{}.$1\" \"left-by-$1\" &\n{}\n",
            id(),
            leave.display(),
            wait_until_written(&format!("\"{}.$1\"", leave.display()))
        );
        write_executable(&leave, &script);
        let leave = leave.to_str().expect("the path is UTF-8");
        let program = home.path().join("agent");
        let agent = agent.replace("LEAVE", leave);
        write_executable(&program, &format!("#!/bin/sh\n{agent}\ntouch added\n"));

        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n{}",
            program.display(),
            settings.replace("LEAVE", leave)
        ));
        repo.commit("add nook.toml");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(self.repo.path());
        command
    }

    /// What a command prints that succeeds. `nook run --wait` does if the task passed.
    fn stdout(&self, args: &[&str]) -> String {
        let output = self.command(args).output().expect("nook should run");
        assert!(output.status.success(), "{}", stderr_of(&output));
        stdout_of(&output)
    }

    /// The process that `LEAVE <name>` left.
    fn left_by(&self, name: &str) -> Left {
        let file = self.home.path().join(format!("leave.{name}"));
        let pid = fs::read_to_string(file).expect("the process wrote its ID");
        Left(Pid::from_raw(pid.parse().expect("it is a number")).expect("it is valid"))
    }

    fn left_running(&self) -> Value {
        let json = self.stdout(&["status", "1", "--json"]);
        let mut json: Value = serde_json::from_str(&json).expect("the output is JSON");
        json["task"]["left_running"].take()
    }
}

/// A process that Nook did not stop. It ends by itself when the home of the test is gone.
struct Left(Pid);

#[test]
fn what_each_step_leaves_running_is_named_and_goes_on_and_the_task_passes() {
    let fixture = Fixture::new(
        "LEAVE agent",
        "[worktree]\nsetup = \"LEAVE setup\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"LEAVE gate\"\n\
         [[gate]]\nname = \"lint\"\ncommand = \"true\"\n",
    );
    let _stop = StopDaemon(&fixture.home);

    fixture.stdout(&["run", "a prompt", "--wait"]);

    let left = ["setup", "agent", "gate"].map(|name| fixture.left_by(name));
    let text = fixture.stdout(&["status", "1"]);
    let json = fixture.left_running();
    let terminal = Terminal::spawn(
        fixture.command(&[]),
        &TerminalOptions::default().size(40, 160),
    );
    terminal.wait_for_text(LONG, "✓ 1 ");
    terminal.send(b"\r");
    // Nothing more is added to the list after this.
    terminal.wait_for_text(LONG, "Nook could not push the task");
    // The last item opens what is seldom needed. Past what the agent did and where it started is
    // the gate, the last step that left something.
    terminal.send(b"G\r");
    terminal.wait_for_text(LONG, "still ran afterwards");
    terminal.send(b"jj");
    terminal.wait_for_text(LONG, "what test left running");
    terminal.wait_for_text(LONG, &format!("{}  ", left[2].0.as_raw_nonzero()));

    assert!(text.starts_with("task 1 passed\n"), "{text}");
    let steps = json.as_array().expect("it is an array");
    let names = steps.iter().map(|step| [&step["step"], &step["name"]]);
    let names: Vec<[&Value; 2]> = names.collect();
    assert_eq!(
        names,
        [["setup", "setup"], ["agent", "agent"], ["check-1", "test"]]
    );
    for ((step, left), by) in steps.iter().zip(&left).zip(["setup", "agent", "gate"]) {
        let pid = left.0.as_raw_nonzero().get();
        assert_eq!(step["run"], 1);
        assert_eq!(
            step["processes"].as_array().map(Vec::len),
            Some(1),
            "{json}"
        );
        assert_eq!(step["processes"][0]["pid"], json!(pid));
        let command = step["processes"][0]["command"].as_str().expect("a text");
        let by = format!("left-by-{by}");
        assert!(
            command.starts_with("perl -e ") && command.ends_with(&by),
            "{command}"
        );
        let line = text.lines().find(|line| line.ends_with(&by));
        let line = line.unwrap_or_else(|| panic!("{by}: {text}"));
        assert!(line.contains(&format!(" {pid} ")), "{line}");
        assert!(is_alive(left.0), "{by}");
    }
}

/// As when an agent starts the daemon by hand, with the `TMPDIR` of its task, which goes with the task.
#[test]
fn what_a_step_leaves_is_named_also_once_the_temporary_files_of_who_started_the_daemon_are_gone() {
    let gate = "[[gate]]\nname = \"test\"\ncommand = \"LEAVE gate\"\n";
    let fixture = Fixture::new("", gate);
    let temporary = fixture.home.path().join("of-another-task");
    fs::create_dir(&temporary).expect("the directory should be created");
    let mut daemon = fixture.command(&["daemon", "run"]);
    let daemon = daemon.env("TMPDIR", &temporary).spawn();
    let mut daemon = daemon.expect("nook should start");
    let started = daemon.id();
    let _stop = StopDaemon(&fixture.home);
    // So that it does not count as alive once it has ended.
    std::thread::spawn(move || daemon.wait());
    wait_until(LONG, || {
        let pid = running_daemon(&fixture.home.nook_dir());
        let is_it = pid.is_some_and(|pid| pid.as_raw_nonzero().get().cast_unsigned() == started);
        is_it.then_some(()).ok_or("it does not hold the lock yet")
    });
    fs::remove_dir_all(&temporary).expect("it is there");

    fixture.stdout(&["run", "a prompt", "--wait"]);

    let left = fixture.left_by("gate").0.as_raw_nonzero().get();
    let json = fixture.left_running();
    assert_eq!(json[0]["processes"][0]["pid"], json!(left), "{json}");
}

#[test]
fn a_gate_that_leaves_nothing_is_not_mentioned() {
    // What stays in the process group of the gate is stopped, so it does not still run.
    let gate = format!("{} & true", run_until_stopped());
    let fixture = Fixture::new(
        "",
        &format!("[[gate]]\nname = \"test\"\ncommand = \"{gate}\"\n"),
    );
    let _stop = StopDaemon(&fixture.home);

    fixture.stdout(&["run", "a prompt", "--wait"]);

    let text = fixture.stdout(&["status", "1"]);
    assert!(text.starts_with("task 1 passed\n"), "{text}");
    assert!(!text.contains("still ran"), "{text}");
    assert_eq!(fixture.left_running(), json!([]));
}
