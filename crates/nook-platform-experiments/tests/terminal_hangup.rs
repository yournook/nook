use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio, id};
use std::time::Duration;

use nook_platform_experiments::{
    KillOnDrop, Signal, live_process, live_processes_in_session, os_version, report, signal,
};
use nook_test_support::{TempHome, wait_until};

const EXPERIMENT: &str = "terminal-hangup";
const DEADLINE: Duration = Duration::from_secs(10);

/// Writes to a log what a process meets when its terminal goes away. It
/// survives `SIGHUP`, because it handles it. A job in the background may not
/// read from the terminal, so it waits for a file instead.
///
/// It ends with short waits, not one long sleep. Perl runs a handler between two
/// operations, so a signal that arrives just before a sleep blocks is not logged
/// until the sleep ends. It also ends when `{test}`, the process of the test, is gone.
const WATCHER: &str = r#"
use strict;
use IO::Handle;
my ($log_file, $go_file) = @ARGV;
open my $log, ">>", $log_file or die;
$log->autoflush(1);
$SIG{HUP} = sub { print $log "SIGHUP\n" };
print $log "ready\n";
if ($go_file) {
    select undef, undef, undef, 0.01 until -e $go_file || !kill 0, {test};
} else {
    my $read;
    do { $read = sysread STDIN, my $buffer, 100 } while !defined $read && $!{EINTR};
    print $log "read: ", defined $read ? "$read bytes" : $!, "\n";
}
my $written = syswrite STDOUT, "x";
print $log "write: ", defined $written ? "ok" : $!, "\n";
print $log "done\n";
select undef, undef, undef, 0.01 while kill 0, {test};
"#;

/// Starts a process that owns a terminal, as the daemon does, with `script`
/// on it. Returns the process and the session ID of the terminal.
fn start_holder(script: &str, dir: &Path) -> (Child, u32) {
    let mut holder = Command::new(env!("CARGO_BIN_EXE_terminal-holder"))
        .args([script, &WATCHER.replace("{test}", &id().to_string())])
        .arg(dir)
        .stdout(Stdio::piped())
        .spawn()
        .expect("the holder should start");
    let mut line = String::new();
    BufReader::new(holder.stdout.take().expect("stdout is piped"))
        .read_line(&mut line)
        .expect("the holder's output should be read");
    let sid = line
        .trim_end()
        .parse()
        .expect("the holder should print the session ID");
    (holder, sid)
}

fn wait_for_line(log: &Path, line: &str) -> Vec<String> {
    wait_until(DEADLINE, || {
        let text =
            fs::read_to_string(log).map_err(|error| format!("{}: {error}", log.display()))?;
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        if lines.iter().any(|found| found == line) {
            Ok(lines)
        } else {
            Err(format!("{} has no line {line:?}: {lines:?}", log.display()))
        }
    })
}

/// Kills the process that owns the terminal, as a crash of the daemon would.
fn kill_holder(mut holder: Child) {
    signal(holder.id(), Signal::Kill);
    holder.wait().expect("the holder should be reaped");
}

fn cleanup(sid: u32) -> KillOnDrop {
    KillOnDrop {
        groups: Vec::new(),
        pids: live_processes_in_session(sid)
            .iter()
            .map(|process| process.pid)
            .collect(),
    }
}

/// What a read from the terminal gives after the hangup.
const READ: &str = if cfg!(target_os = "macos") {
    "read: 0 bytes"
} else {
    "read: Input/output error"
};
const WRITE: &str = "write: Input/output error";

#[test]
fn the_agent_gets_sighup_and_its_terminal_stops_working() {
    report(EXPERIMENT, &format!("os: {}", os_version()));
    let dir = TempHome::new();
    let log = dir.path().join("agent");
    let (holder, sid) = start_holder(r#"exec perl -e "$1" "$2/agent""#, dir.path());
    let _holder = KillOnDrop {
        groups: Vec::new(),
        pids: vec![holder.id()],
    };
    wait_for_line(&log, "ready");
    let _cleanup = cleanup(sid);

    kill_holder(holder);

    wait_for_line(&log, "SIGHUP");
    let lines = wait_for_line(&log, "done");
    report(EXPERIMENT, &format!("the agent: {lines:?}"));
    for expected in [READ, WRITE] {
        assert!(lines.iter().any(|line| line == expected), "{lines:?}");
    }
    assert!(live_process(sid).is_some());
    report(EXPERIMENT, "an agent that handles SIGHUP keeps running");
}

#[test]
fn a_job_in_the_background_gets_no_signal() {
    let dir = TempHome::new();
    let path = |name: &str| dir.path().join(name);
    let (holder, sid) = start_holder(
        r#"exec bash -c '
            set -m
            perl -e "$1" "$2/background" "$2/go" &
            perl -e "$1" "$2/foreground"
            exit
        ' bash "$1" "$2""#,
        dir.path(),
    );
    let _holder = KillOnDrop {
        groups: Vec::new(),
        pids: vec![holder.id()],
    };
    wait_for_line(&path("background"), "ready");
    wait_for_line(&path("foreground"), "ready");
    let _cleanup = cleanup(sid);

    kill_holder(holder);

    wait_until(DEADLINE, || live_process(sid).map_or(Ok(()), Err));
    wait_for_line(&path("foreground"), "SIGHUP");
    let foreground = wait_for_line(&path("foreground"), "done");
    report(EXPERIMENT, &format!("foreground job: {foreground:?}"));
    for expected in [READ, WRITE] {
        assert!(
            foreground.iter().any(|line| line == expected),
            "{foreground:?}"
        );
    }

    // Only now, so that a signal would already be in the log.
    fs::write(path("go"), "").expect("the go file should be written");
    let background = wait_for_line(&path("background"), "done");
    report(EXPERIMENT, &format!("background job: {background:?}"));
    assert_eq!(background, ["ready", WRITE, "done"]);
    assert_eq!(live_processes_in_session(sid).len(), 2);
    report(
        EXPERIMENT,
        "the shell that led the session is gone; both jobs are still found by its session ID",
    );
}
