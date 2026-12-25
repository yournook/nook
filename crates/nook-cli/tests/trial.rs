//! Tests of trying the setup and the gates once with `nook init`, through the binary and the
//! daemon that it starts.

mod common;

use std::fs;
use std::process::{Child, Command, Output, Stdio};

use common::{LONG, StopDaemon, is_alive, pid_in_lock};
use nook_test_support::{
    TempHome, Terminal, TerminalOptions, TestRepo, live_processes_in_group, run_until_stopped,
    stderr_of, stdout_of, wait_until, worktree_paths, write_executable,
};
use rustix::process::{Pid, Signal, kill_process};

const COMMIT: &str = "git add :/nook.toml && git commit -m \"Add nook.toml\" -- :/nook.toml\n";
const SUGGESTION: &str = "Correct the code, or take the command out of nook.toml. Then try again \
                          with `nook init --try`.\n";

/// A repository with one commit and a `nook.toml` that is not committed.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    /// What a trial must not change.
    before: String,
}

impl Fixture {
    /// In `settings`, `GROUP` writes the process group of the command down, `WAIT` does that
    /// and then runs until it is stopped, with a process in the background, and `HOME` is the
    /// directory of the test.
    fn new(settings: &str) -> Self {
        let home = TempHome::new();
        let group = format!("echo $$ >> {}/groups", home.path().display());
        let runs = run_until_stopped();
        let settings = settings
            .replace("WAIT", &format!("{runs} & GROUP; {runs}"))
            .replace("GROUP", &group)
            .replace("HOME", &home.path().display().to_string());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("README", "committed").commit("start");
        repo.write("README", "changed since").write("new", "");
        repo.write_nook_toml(&settings);
        let before = state(&repo);
        Self { home, repo, before }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(self.repo.path());
        command
    }

    fn output(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("nook should run")
    }

    /// Starts `nook init --try` and waits until the command `WAIT` runs.
    fn start_and_wait(&self) -> Child {
        let nook = self
            .command(&["init", "--try"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("nook should start");
        wait_until(LONG, || match self.groups().last() {
            Some(&group) if !live_processes_in_group(group).is_empty() => Ok(()),
            _ => Err("no command runs"),
        });
        nook
    }

    /// The process groups of the commands that have run.
    fn groups(&self) -> Vec<u32> {
        let written = fs::read_to_string(self.home.path().join("groups")).unwrap_or_default();
        let lines = written.split_inclusive('\n');
        lines
            .filter_map(|line| line.strip_suffix('\n')?.parse().ok())
            .collect()
    }

    /// Checks that `commands` of them ran `GROUP` or `WAIT`, and that nothing is left of the
    /// trial.
    #[track_caller]
    fn assert_nothing_left(&self, commands: usize) {
        let groups = self.groups();
        assert_eq!(groups.len(), commands, "{groups:?}");
        for group in groups {
            assert_eq!(live_processes_in_group(group), Vec::<u32>::new());
        }
        assert_eq!(state(&self.repo), self.before);
        assert_eq!(worktree_paths(self.repo.path()), [self.repo.path()]);
        assert_eq!(self.trials(), 0);
    }

    /// How many trials have files.
    fn trials(&self) -> usize {
        fs::read_dir(self.home.nook_dir().join("trials")).map_or(0, Iterator::count)
    }
}

/// The branches, the worktrees, and the files of `repo`.
fn state(repo: &TestRepo) -> String {
    [
        &["for-each-ref"][..],
        &["worktree", "list", "--porcelain"],
        &["status", "--porcelain", "--branch"],
        &["diff"],
    ]
    .map(|args| repo.git(args))
    .concat()
}

fn send(signal: Signal, nook: &Child) {
    let pid = Pid::from_raw(nook.id().cast_signed()).expect("the pid is valid");
    kill_process(pid, signal).expect("the signal should be sent");
}

/// Checks that `parts` are in `text` in this order.
#[track_caller]
fn assert_in_order(text: &str, parts: &[&str]) {
    let mut rest = text;
    for part in parts {
        let (_, after) = rest
            .split_once(part)
            .unwrap_or_else(|| panic!("{part:?} is missing: {text}"));
        rest = after;
    }
}

#[test]
fn gates_that_pass_run_as_those_of_a_task_without_the_number_of_one() {
    let fixture = Fixture::new(
        "[env]\nDATABASE = \"db-$NOOK_TASK_ID-$NOOK_PROJECT\"\n\
         [worktree]\nsetup = \"GROUP; touch made\"\ncopy = [\"new\"]\n\
         [[gate]]\nname = \"files\"\n\
         command = \"GROUP; test -e made && test -e new && grep -x committed README\"\n\
         [[gate]]\nname = \"variables\"\nexclusive = true\n\
         command = \"GROUP; touch $TMPDIR/file && \
         echo $NOOK_TASK_ID $DATABASE $NOOK_PROJECT $TMPDIR > HOME/seen\"\n",
    );
    let _stop = StopDaemon(&fixture.home);

    let output = fixture.output(&["init", "--try"]);

    let stdout = stdout_of(&output);
    assert!(output.status.success(), "{stdout}{}", stderr_of(&output));
    assert_in_order(
        &stdout,
        &[
            "kept the existing ",
            "the setup runs\nthe setup passed (",
            "the gate \"files\" runs\nthe gate \"files\" passed (",
            "the gate \"variables\" runs\nthe gate \"variables\" passed (",
            "Everything passed. The worktree of the trial is gone.\n",
            "commit it to the default branch. Nook reads it only from there.\n",
            COMMIT,
        ],
    );
    let seen = fs::read_to_string(fixture.home.path().join("seen")).expect("the gate ran");
    let [id, database, project, tmp] = seen.split_whitespace().collect::<Vec<_>>()[..] else {
        panic!("{seen}");
    };
    assert!(tmp.ends_with(&format!("/trials/{project}/tmp")), "{seen}");
    assert_eq!(id, "0");
    assert!(project.starts_with("repo-"), "{seen}");
    assert_eq!(database, format!("db-0-{project}"));
    fixture.assert_nothing_left(3);

    // The trial is no task, and the next task is the first one.
    let status = stdout_of(&fixture.output(&["status", "--json"]));
    let status: serde_json::Value = serde_json::from_str(&status).expect("the output is JSON");
    assert_eq!(status["tasks"], serde_json::json!([]));
}

/// Go makes each module read-only that it downloads.
#[test]
fn read_only_directories_do_not_stop_this_trial_or_the_next_one() {
    let fixture = Fixture::new(
        "[[gate]]\nname = \"test\"\n\
         command = \"GROUP; for dir in $TMPDIR/made made; do mkdir $dir; touch $dir/file; \
         chmod 500 $dir; done\"\n",
    );
    let _stop = StopDaemon(&fixture.home);
    for trials in 1..=2 {
        let output = fixture.output(&["init", "--try"]);

        let stdout = stdout_of(&output);
        assert!(output.status.success(), "{stdout}{}", stderr_of(&output));
        assert!(stdout.contains("Everything passed."), "{stdout}");
        fixture.assert_nothing_left(trials);
    }
}

#[test]
fn a_gate_that_fails_shows_the_end_of_its_output_and_the_others_still_run() {
    let fixture = Fixture::new(
        "[[gate]]\nname = \"test\"\n\
         command = \"GROUP; seq -f 'line %g.' 30; printf 'bad \\\\033[2Jthing\\\\n' >&2; exit 3\"\n\
         [[gate]]\nname = \"lint\"\ncommand = \"GROUP\"\n",
    );
    let _stop = StopDaemon(&fixture.home);

    let output = fixture.output(&["init", "--try"]);

    let stdout = stdout_of(&output);
    assert_eq!(output.status.code(), Some(1), "{stdout}");
    assert_in_order(
        &stdout,
        &[
            "the gate \"test\" did not pass: ",
            "3 (",
            "s)\n  line 11.\n",
            "  line 30.\n  bad thing\n",
            "the gate \"lint\" passed (",
            SUGGESTION,
            COMMIT,
        ],
    );
    assert!(!stdout.contains("line 10."), "{stdout}");
    assert_eq!(stderr_of(&output), "");
    fixture.assert_nothing_left(2);
}

#[test]
fn a_gate_that_takes_too_long_is_stopped() {
    let fixture = Fixture::new(
        "[[gate]]\nname = \"slow\"\ncommand = \"WAIT\"\ntimeout = \"1s\"\n\
         [[gate]]\nname = \"lint\"\ncommand = \"GROUP\"\n",
    );
    let _stop = StopDaemon(&fixture.home);

    let output = fixture.output(&["init", "--try"]);

    let stdout = stdout_of(&output);
    assert_eq!(output.status.code(), Some(1), "{stdout}");
    assert_in_order(
        &stdout,
        &[
            "the gate \"slow\" did not pass: did not finish in 1s (",
            "the gate \"lint\" passed (",
            SUGGESTION,
        ],
    );
    fixture.assert_nothing_left(2);
}

#[test]
fn no_gate_runs_after_a_setup_that_fails() {
    let fixture = Fixture::new(
        "[worktree]\nsetup = \"GROUP; echo no network; exit 1\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"GROUP\"\n",
    );
    let _stop = StopDaemon(&fixture.home);

    let output = fixture.output(&["init", "--try"]);

    let stdout = stdout_of(&output);
    assert_eq!(output.status.code(), Some(1), "{stdout}");
    assert_in_order(
        &stdout,
        &["the setup did not pass: ", "\n  no network\n", SUGGESTION],
    );
    assert!(!stdout.contains("the gate \""), "{stdout}");
    fixture.assert_nothing_left(1);
}

/// The setup can have made a database before it failed.
#[test]
fn the_teardown_is_tried_last_also_after_a_setup_that_fails() {
    for (setup, others) in [("true", 1), ("exit 1", 0)] {
        let fixture = Fixture::new(&format!(
            "[worktree]\nsetup = \"GROUP; {setup}\"\n\
             teardown = \"GROUP; echo the database of $NOOK_TASK_ID; exit 3\"\n\
             [[gate]]\nname = \"test\"\ncommand = \"GROUP\"\n"
        ));
        let _stop = StopDaemon(&fixture.home);

        let output = fixture.output(&["init", "--try"]);

        let stdout = stdout_of(&output);
        assert_eq!(output.status.code(), Some(1), "{stdout}");
        let parts = [
            "the setup runs\n",
            "the teardown runs\nthe teardown did not pass: ",
            "\n  the database of 0\n",
            SUGGESTION,
        ];
        assert_in_order(&stdout, &parts);
        let (before, _) = stdout.split_once("the teardown runs").expect("it runs");
        let gates = before.matches("the gate \"test\" passed").count();
        assert_eq!(gates, others, "{stdout}");
        fixture.assert_nothing_left(2 + others);
    }
}

const SETUP_WAITS: &str = "[worktree]\nsetup = \"WAIT\"\nteardown = \"GROUP\"\n\
                           [[gate]]\nname = \"test\"\ncommand = \"GROUP\"\n";
const GATE_WAITS: &str = "[worktree]\nteardown = \"GROUP\"\n\
                          [[gate]]\nname = \"test\"\ncommand = \"WAIT\"\n\
                          [[gate]]\nname = \"lint\"\ncommand = \"GROUP\"\n";

#[test]
fn ctrl_c_stops_the_step_that_runs_and_everything_is_removed_when_nook_ends() {
    for settings in [SETUP_WAITS, GATE_WAITS] {
        let fixture = Fixture::new(settings);
        let _stop = StopDaemon(&fixture.home);
        let nook = fixture.start_and_wait();

        send(Signal::INT, &nook);
        let output = nook.wait_with_output().expect("nook should end");

        let stdout = stdout_of(&output);
        assert_eq!(output.status.code(), Some(1), "{stdout}");
        assert_in_order(&stdout, &["The trial was stopped.", COMMIT]);
        assert!(!stdout.contains("passed"), "{stdout}");
        fixture.assert_nothing_left(1);
    }
}

#[test]
fn a_trial_ends_with_the_client_that_started_it() {
    let fixture = Fixture::new(GATE_WAITS);
    let _stop = StopDaemon(&fixture.home);
    let mut nook = fixture.start_and_wait();

    send(Signal::KILL, &nook);
    nook.wait().expect("nook should end");

    wait_until(LONG, || match fixture.trials() {
        0 => Ok(()),
        _ => Err("the trial is still there"),
    });
    fixture.assert_nothing_left(1);
}

#[test]
fn a_daemon_that_is_stopped_ends_the_trial_first() {
    let fixture = Fixture::new(GATE_WAITS);
    let _stop = StopDaemon(&fixture.home);
    let nook = fixture.start_and_wait();

    let stopped = fixture.output(&["daemon", "stop"]);

    assert!(stopped.status.success(), "{}", stderr_of(&stopped));
    let output = nook.wait_with_output().expect("nook should end");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    fixture.assert_nothing_left(1);
}

#[test]
fn the_next_daemon_removes_the_trial_of_one_that_was_killed() {
    let fixture = Fixture::new(GATE_WAITS);
    let _stop = StopDaemon(&fixture.home);
    let nook = fixture.start_and_wait();
    let daemon = pid_in_lock(&fixture.home).expect("a daemon should run");

    kill_process(daemon, Signal::KILL).expect("SIGKILL should be sent");
    wait_until(LONG, || {
        (!is_alive(daemon)).then_some(()).ok_or("still alive")
    });
    let output = nook.wait_with_output().expect("nook should end");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let group = fixture.groups()[0];
    assert_ne!(live_processes_in_group(group), Vec::<u32>::new());
    assert_eq!(fixture.trials(), 1);

    let status = fixture.output(&["status"]);

    assert!(status.status.success(), "{}", stderr_of(&status));
    fixture.assert_nothing_left(1);
}

#[test]
fn what_cannot_be_tried_says_why() {
    let nothing = Fixture::new("max_parallel = 2\n");
    let _stop_first = StopDaemon(&nothing.home);
    let output = nothing.output(&["init", "--try"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = stderr_of(&output);
    assert!(stderr.contains("no gate and no setup"), "{stderr}");
    nothing.assert_nothing_left(0);

    let home = TempHome::new();
    let _stop_second = StopDaemon(&home);
    let repo = TestRepo::init(home.path().join("empty"));
    let output = home
        .command(env!("CARGO_BIN_EXE_nook"))
        .args(["init", "--preset", "rust", "--try"])
        .current_dir(repo.path())
        .output()
        .expect("nook should run");
    assert_eq!(output.status.code(), Some(1));
    let stderr = stderr_of(&output);
    assert!(stderr.contains("no commit yet"), "{stderr}");
    // The project is there all the same, and so is what to do next.
    assert!(stdout_of(&output).ends_with(COMMIT));
}

/// A home where the gates for Rust run `cargo`, a script that does `script`, and a repository
/// of that kind without a `nook.toml`.
fn rust_project(home: &TempHome, script: &str) -> TestRepo {
    let bin = home.path().join("bin");
    fs::create_dir(&bin).expect("the directory should be created");
    write_executable(&bin.join("cargo"), &format!("#!/bin/sh\n{script}\n"));
    fs::create_dir_all(home.nook_dir()).expect("the directory should be created");
    let path = format!("[env]\nPATH = \"{}:/usr/bin:/bin\"\n", bin.display());
    fs::write(home.nook_dir().join("nook.toml"), path).expect("the file should be written");
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("Cargo.toml", "").commit("start");
    repo
}

/// Opens the board, adds the project `repo` with the file that Nook offers, and waits until
/// it asks about the trial.
fn add_in_the_terminal_ui(home: &TempHome, repo: &TestRepo) -> Terminal {
    let mut command = home.command(env!("CARGO_BIN_EXE_nook"));
    command.current_dir(repo.path());
    let terminal = Terminal::spawn(command, &TerminalOptions::default().size(40, 140));
    terminal.wait_for_text(LONG, "repo is not in nook. n adds it.");
    terminal.send(b"n");
    terminal.wait_for_text(LONG, "~/repo");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Nook recognized Rust");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Try the gates?");
    terminal
}

#[test]
fn the_terminal_ui_tries_the_gates_after_y_and_commits_nothing() {
    let home = TempHome::new();
    let ran = home.path().join("ran");
    let script = format!(
        "echo \"$1\" >> '{}'; test \"$1\" != clippy || {{ echo a warning; exit 1; }}",
        ran.display()
    );
    let repo = rust_project(&home, &script);
    let _stop = StopDaemon(&home);

    let terminal = add_in_the_terminal_ui(&home, &repo);
    assert!(!ran.exists());
    terminal.send(b"y");

    // The last line of the dialog, because a screen can be read while it is drawn.
    terminal.wait_for_text(LONG, COMMIT.trim_end());
    let shown = terminal.screen_text();
    let says = "What does not pass now fails in every task";
    assert!(shown.contains(says), "{shown}");
    assert!(shown.contains("a warning"), "{shown}");
    let commands = fs::read_to_string(&ran).expect("the gates ran");
    assert_eq!(commands, "fmt\nclippy\ntest\n");
    assert_eq!(repo.git(&["status", "--porcelain"]).trim(), "?? nook.toml");
    assert_eq!(worktree_paths(repo.path()), [repo.path()]);
}

#[test]
fn a_trial_in_the_terminal_ui_ends_with_esc_and_with_the_terminal_ui() {
    for is_killed in [false, true] {
        let home = TempHome::new();
        let group_file = home.path().join("group");
        // The file is there only once all of it is written.
        let script = format!(
            "echo $$ > '{0}.new'; mv '{0}.new' '{0}'; {1}",
            group_file.display(),
            run_until_stopped()
        );
        let repo = rust_project(&home, &script);
        let _stop = StopDaemon(&home);
        let terminal = add_in_the_terminal_ui(&home, &repo);
        terminal.send(b"y");
        let process: u32 = wait_until(LONG, || {
            let written = fs::read_to_string(&group_file).map_err(|error| error.to_string())?;
            written.trim().parse().map_err(|_| written)
        });
        let pid = Pid::from_raw(process.cast_signed()).expect("the pid is valid");
        assert!(is_alive(pid));

        if is_killed {
            let ui = Pid::from_raw(terminal.pid().cast_signed()).expect("the pid is valid");
            kill_process(ui, Signal::KILL).expect("SIGKILL should be sent");
        } else {
            terminal.send(b"\x1b");
            terminal.wait_for_text(LONG, "The trial was stopped.");
        }

        wait_until(LONG, || {
            let trials = fs::read_dir(home.nook_dir().join("trials")).map_or(0, Iterator::count);
            match (is_alive(pid), trials) {
                (false, 0) => Ok(()),
                left => Err(left),
            }
        });
        assert_eq!(worktree_paths(repo.path()), [repo.path()]);
    }
}

#[test]
fn on_a_terminal_the_commands_run_only_after_a_yes() {
    for (answer, is_yes) in [
        ("\n", false),
        ("no\n", false),
        ("y\n", true),
        ("Yes\n", true),
    ] {
        let home = TempHome::new();
        let ran = home.path().join("ran");
        let repo = rust_project(&home, &format!("echo \"$1\" >> '{}'", ran.display()));
        let _stop = StopDaemon(&home);
        let mut command = home.command(env!("CARGO_BIN_EXE_nook"));
        command.arg("init").current_dir(repo.path());
        let mut terminal = Terminal::spawn(command, &TerminalOptions::default().size(400, 160));

        terminal.wait_for_text(LONG, "nook.toml? [Y/n");
        terminal.send(b"y\n");
        terminal.wait_for_text(LONG, "This runs these commands of the project");
        terminal.wait_for_text(LONG, "Try them? [y/N]");
        assert!(!ran.exists());
        terminal.send(answer.as_bytes());

        let status = terminal.wait_for_exit(LONG);
        let shown = terminal.screen_text();
        assert!(status.success(), "{shown}");
        let commands = fs::read_to_string(&ran).unwrap_or_default();
        let expected = if is_yes { "fmt\nclippy\ntest\n" } else { "" };
        assert_eq!(commands, expected, "{answer:?}: {shown}");
        assert!(shown.contains(COMMIT.trim_end()), "{shown}");
    }
}
