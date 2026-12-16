use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;

use nook_test_support::TempHome;

fn nook(home: &TempHome) -> std::process::Command {
    home.command(env!("CARGO_BIN_EXE_nook"))
}

#[test]
fn runs_without_nook_log() {
    let home = TempHome::new();
    let output = nook(&home).output().expect("nook should run");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
}

#[test]
fn invalid_nook_log_reports_the_value_and_its_cause() {
    let home = TempHome::new();
    let output = nook(&home)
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
        .env("NOOK_LOG", OsString::from_vec(vec![0xff]))
        .output()
        .expect("nook should run");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("could not read NOOK_LOG"), "{stderr}");
}
