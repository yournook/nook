use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;

use nook_test_support::{TempHome, stderr_of};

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
