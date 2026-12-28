//! Tests of removing what a task left behind after a crash, through the binary and the daemon that
//! it starts. They protect `docs/security-model.md#what-nook-protects`,
//! "What is left is looked for later."

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Output, id};
use std::thread::sleep;
use std::time::Duration;

use common::{LONG, StopDaemon, is_alive, pid_in_lock};
use nook_test_support::{
    TempHome, TestRepo, run_until_stopped, stderr_of, wait_until, wait_until_written,
    write_executable,
};
use rustix::process::{Pid, Signal, kill_process};

/// The process that the agent leaves. The programs of macOS, such as Perl, hide their environment,
/// and this one does not.
const LEFT: &str = "leftovers::runs_until_the_test_ends";

/// Where [`LEFT`] writes its ID, and the ID of the test.
const FILE_VAR: &str = "NOOK_TEST_LEFT_FILE";
const TEST_VAR: &str = "NOOK_TEST_LEFT_BY";

#[test]
#[ignore = "runs as a process of another test"]
fn runs_until_the_test_ends() {
    let Some(file) = std::env::var_os(FILE_VAR).map(PathBuf::from) else {
        return;
    };
    let test = std::env::var(TEST_VAR).expect("the test names itself");
    let test = Pid::from_raw(test.parse().expect("it is a number")).expect("it is valid");
    fs::write(&file, id().to_string()).expect("the file should be written");
    while is_alive(test) {
        sleep(Duration::from_millis(100));
    }
}

/// The step never ended for Nook, so only the environment says whose the process is.
#[test]
fn the_next_daemon_removes_what_a_task_left_whose_daemon_was_killed() {
    let home = TempHome::new();
    let started = home.path().join("started");
    let agent = home.path().join("agent");
    let this = std::env::current_exe().expect("the test binary has a path");
    let script = format!(
        "#!/bin/sh\n\
         export {FILE_VAR}=\"$TMPDIR/pid\" {TEST_VAR}={}\n\
         perl -e 'use POSIX; setsid(); exec @ARGV' '{}' {LEFT} --exact --ignored &\n\
         {}\n\
         cp \"$TMPDIR/pid\" '{started}.new' && mv '{started}.new' '{started}'\n\
         exec {}\n",
        id(),
        this.display(),
        wait_until_written("\"$TMPDIR/pid\""),
        run_until_stopped(),
        started = started.display(),
    );
    write_executable(&agent, &script);
    let repo = TestRepo::init(home.path().join("repo"));
    repo.set_user();
    repo.write_nook_toml(&format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
        agent.display()
    ));
    repo.commit("add nook.toml");
    home.register_project("app", repo.path());
    let nook = |args: &[&str]| -> Output {
        let mut command = home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(repo.path());
        let output = command.output().expect("nook should run");
        assert!(output.status.success(), "{}", stderr_of(&output));
        output
    };
    let _stop = StopDaemon(&home);
    nook(&["run", "a prompt"]);
    let left = wait_until(LONG, || {
        let id = fs::read_to_string(&started).map_err(|error| error.to_string())?;
        id.parse().ok().and_then(Pid::from_raw).ok_or(id)
    });
    let daemon = pid_in_lock(&home).expect("a daemon should run");
    kill_process(daemon, Signal::KILL).expect("SIGKILL should be sent");
    let is_dead = |pid| (!is_alive(pid)).then_some(()).ok_or("still alive");
    wait_until(LONG, || is_dead(daemon));
    let worktrees = home.nook_dir().join("worktrees/app");
    for worktree in fs::read_dir(worktrees).expect("there is a worktree") {
        let worktree = worktree.expect("it can be read").path();
        fs::remove_dir_all(worktree).expect("a person can remove it");
    }
    let temporary = home.nook_dir().join("tmp/app/1");
    assert!(is_alive(left) && temporary.join("pid").exists());

    nook(&["status"]);

    wait_until(LONG, || is_dead(left));
    let says = "removed the temporary files";
    let log = wait_until(LONG, || {
        let log = fs::read_to_string(home.nook_dir().join("daemon.log")).unwrap_or_default();
        if log.contains(says) {
            Ok(log)
        } else {
            Err(log)
        }
    });
    assert!(!temporary.exists());
    let line = log.lines().find(|line| line.contains(says));
    let line = line.expect("it is there");
    assert!(line.contains("whose=task 1"), "{line}");
    assert!(line.contains(" MB\""), "{line}");
}
