//! A daemon that supervises a process group stops it on `SIGTERM` and exits 0.
//!
//! The signal must not end the test, so this test binary runs again as the daemon, in
//! `supervising_daemon_fixture`. Cargo gives the `nook` binary only to the tests of `nook-cli`.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use nook_core::service::daemon::Daemon;
use nook_core::system::paths::NookDir;
use nook_test_support::{
    TempHome, end_with_the_parent, kill_process_group, live_processes_in_group, run_until_stopped,
    wait_until,
};
use rustix::process::{Pid, Signal, kill_process};

const HOME_VAR: &str = "NOOK_DAEMON_FIXTURE_HOME";
/// The process ends with the real test, so a fixture that ends without stopping it is noticed.
const RUNS_VAR: &str = "NOOK_DAEMON_FIXTURE_RUNS";
const FIXTURE: &str = "daemon_shutdown::supervising_daemon_fixture";
const LONG: Duration = Duration::from_secs(30);
const EXIT_DEADLINE: Duration = Duration::from_secs(10);

/// Does nothing unless the real test starts it with `NOOK_DAEMON_FIXTURE_HOME`.
#[test]
#[ignore = "runs only as the daemon process of `sigterm_stops_the_daemon_and_its_process_group`"]
fn supervising_daemon_fixture() {
    let Some(home) = std::env::var_os(HOME_VAR) else {
        return;
    };
    end_with_the_parent();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the runtime should start");
    runtime.block_on(async {
        let daemon = Daemon::start(&NookDir::new(std::path::Path::new(&home).join(".nook")))
            .await
            .expect("the daemon should start");
        let mut supervised = tokio::process::Command::new("/bin/sh");
        supervised
            .args(["-c", &format!("eval \"${RUNS_VAR}\"")])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let pgid = daemon
            .supervisor()
            .spawn(supervised, None)
            .expect("the process should start")
            .pgid;
        let mut stdout = std::io::stdout();
        writeln!(stdout, "pgid {pgid}").expect("stdout should be written");
        stdout.flush().expect("stdout should be flushed");
        daemon.run().await.expect("the daemon should shut down");
    });
}

/// Also when the test panics.
struct Cleanup {
    fixture: Child,
    pgid: Option<u32>,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = self.fixture.kill();
        let _ = self.fixture.wait();
        if let Some(pgid) = self.pgid {
            kill_process_group(pgid);
        }
    }
}

#[test]
fn sigterm_stops_the_daemon_and_its_process_group() {
    let home = TempHome::new();
    let mut fixture = Command::new(std::env::current_exe().expect("the test binary has a path"))
        .args([
            FIXTURE,
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(HOME_VAR, home.path())
        .env(RUNS_VAR, format!("exec {}", run_until_stopped()))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the fixture should start");
    let stdout = fixture.stdout.take().expect("stdout is piped");
    let fixture_pid = fixture.id();
    let mut cleanup = Cleanup {
        fixture,
        pgid: None,
    };

    // On a thread, so a fixture that hangs before printing fails the test instead of blocking it.
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            // libtest prints "test <name> ... " before the test's own output.
            if let Some((_, pgid)) = line.split_once("pgid ") {
                let _ = sender.send(pgid.parse::<u32>().expect("the group ID is a number"));
            }
        }
    });
    let pgid = receiver
        .recv_timeout(LONG)
        .expect("the fixture should print the group ID");
    cleanup.pgid = Some(pgid);
    assert_ne!(live_processes_in_group(pgid), Vec::<u32>::new());

    kill_process(
        Pid::from_raw(fixture_pid.cast_signed()).expect("the pid is valid"),
        Signal::TERM,
    )
    .expect("SIGTERM should be sent");

    let status = wait_until(EXIT_DEADLINE, || {
        cleanup
            .fixture
            .try_wait()
            .expect("the fixture should be waited for")
            .ok_or("the daemon is still running")
    });
    assert_eq!(status.code(), Some(0), "{status}");
    assert_eq!(live_processes_in_group(pgid), Vec::<u32>::new());
}
