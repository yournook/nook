use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::time::Duration;

use nook_test_support::{TempHome, Terminal, TerminalOptions, stderr_of};

fn nook(home: &TempHome) -> std::process::Command {
    home.command(env!("CARGO_BIN_EXE_nook"))
}

#[test]
fn nook_without_a_command_prints_the_help_when_its_output_is_not_a_terminal() {
    let home = TempHome::new();
    let output = nook(&home).output().expect("nook should run");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{}", stderr_of(&output));
    assert!(stdout.contains("Usage: nook"), "{stdout}");
    assert!(stdout.contains("Commands:"), "{stdout}");
    assert!(
        stdout.contains("Without a command, nook opens the board"),
        "{stdout}"
    );
    assert!(!home.nook_dir().exists(), "nothing was started or created");
}

/// The board needs both, to show itself and to hear the keys.
#[test]
fn nook_without_a_command_prints_the_help_when_only_one_side_is_a_terminal() {
    for redirected in ["</dev/null", ">said"] {
        let home = TempHome::new();
        let mut shell = home.command("sh");
        let script = format!("exec \"$0\" {redirected}");
        shell.args(["-c", &script, env!("CARGO_BIN_EXE_nook")]);
        shell.current_dir(home.path());
        let size = TerminalOptions::default().size(60, 120);
        let mut terminal = Terminal::spawn(shell, &size);

        let status = terminal.wait_for_exit(Duration::from_secs(30));
        let file = fs::read_to_string(home.path().join("said")).unwrap_or_default();
        let said = terminal.screen_text() + &file;
        assert!(status.success(), "{redirected}: {said}");
        assert!(said.contains("Usage: nook"), "{redirected}: {said}");
        assert!(!home.nook_dir().exists(), "nothing was started or created");
    }
}

#[test]
fn invalid_nook_log_reports_the_value_and_its_cause() {
    let home = TempHome::new();
    let output = nook(&home)
        .args(["daemon", "run"])
        .env("NOOK_LOG", "nook_core=nonsense")
        .output()
        .expect("nook should run");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("invalid NOOK_LOG"), "{stderr}");
    assert_eq!(
        stderr.matches("error parsing level filter").count(),
        1,
        "{stderr}"
    );
}

#[test]
fn non_utf8_nook_log_is_reported() {
    let home = TempHome::new();
    let output = nook(&home)
        .args(["daemon", "run"])
        .env("NOOK_LOG", OsString::from_vec(vec![0xff]))
        .output()
        .expect("nook should run");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("could not read NOOK_LOG"), "{stderr}");
}
