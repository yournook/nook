use std::process::Command;
use std::time::Duration;

use nook_platform_experiments::{
    Process, TerminalSession, live_process, os_version, report, session_of, state_of,
};
use nook_test_support::{run_until_stopped, wait_until};
use tokio::time::timeout;

const EXPERIMENT: &str = "terminal-spawn";
const DEADLINE: Duration = Duration::from_secs(10);

/// In `script`, `$runs` runs until it is stopped.
fn sh(script: &str) -> TerminalSession {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command.env("runs", format!("exec {}", run_until_stopped()));
    TerminalSession::start(command, 24, 80)
}

#[tokio::test]
async fn a_process_gets_a_new_session_and_a_controlling_terminal() {
    report(EXPERIMENT, &format!("os: {}", os_version()));
    let mut session = sh(r#"
        for fd in 0 1 2; do test -t $fd && echo "fd $fd is a terminal"; done
        echo "through /dev/tty" > /dev/tty
        trap 'echo "caught SIGINT"' INT
        sh -c 'echo ready; eval "$runs"'
        read -r line
        echo "read: $line"
        exit 3
    "#);
    session.read_text(DEADLINE, "ready").await;

    let pid = session.sid;
    assert_eq!(live_process(pid), Some(Process { pid, pgid: pid }));
    assert_eq!(session_of(pid), Some(pid));
    for text in [
        "fd 0 is a terminal",
        "fd 1 is a terminal",
        "fd 2 is a terminal",
        "through /dev/tty",
    ] {
        session.read_text(DEADLINE, text).await;
    }
    report(
        EXPERIMENT,
        "the process leads its own session and process group, and /dev/tty is the new terminal",
    );

    // The terminal turns the byte into a signal for its foreground group.
    session.send(b"\x03").await;
    session.read_text(DEADLINE, "caught SIGINT").await;
    session.send(b"hello\r").await;
    session.read_text(DEADLINE, "read: hello").await;
    report(EXPERIMENT, "the byte 0x03 arrives as SIGINT");

    assert_eq!(session.wait(DEADLINE).await.code(), Some(3));
}

#[tokio::test]
async fn the_last_output_survives_the_exit_of_the_process() {
    let mut session = sh("printf 'last words'");

    if cfg!(target_os = "macos") {
        wait_until(DEADLINE, || {
            let state = state_of(session.sid);
            if state.contains('E') {
                Ok(())
            } else {
                Err(format!("the process is not exiting: {state:?}"))
            }
        });
        let exited = timeout(Duration::from_millis(200), session.child.wait()).await;
        assert!(exited.is_err(), "the exit should wait: {exited:?}");
        report(
            EXPERIMENT,
            "unread output: the process hangs in its exit until the output is read",
        );
        session.read_text(DEADLINE, "last words").await;
        session.wait(DEADLINE).await;
        assert!(matches!(session.read().await, Ok(0)));
        report(EXPERIMENT, "end of the output: a read returns 0 bytes");
    } else {
        timeout(DEADLINE, session.child.wait())
            .await
            .expect("the process should exit with its output unread")
            .expect("the process should be reaped");
        report(EXPERIMENT, "unread output: the process exits all the same");
        session.read_text(DEADLINE, "last words").await;
        let end = session.read().await.expect_err("a read should fail");
        assert_eq!(end.raw_os_error(), Some(nix::errno::Errno::EIO as i32));
        report(EXPERIMENT, "end of the output: a read fails with EIO");
    }
}

#[tokio::test]
async fn the_output_may_not_end_when_the_process_exits() {
    let mut session = TerminalSession::start(
        {
            let mut command = Command::new("bash");
            let script = format!("set -m; {} & echo started", run_until_stopped());
            command.args(["-c", &script]);
            command
        },
        24,
        80,
    );
    session.read_text(DEADLINE, "started").await;
    assert!(session.wait(DEADLINE).await.success());

    let end = timeout(Duration::from_millis(200), session.read()).await;
    if cfg!(target_os = "macos") {
        assert!(matches!(end, Ok(Ok(0))), "{end:?}");
        report(
            EXPERIMENT,
            "a job left in the background: the output ends with the session leader",
        );
    } else {
        assert!(end.is_err(), "{end:?}");
        report(
            EXPERIMENT,
            "a job left in the background: the output does not end while the job runs",
        );
    }
}
