use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::process::Command;

fn nook() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nook"));
    command.env_remove("NOOK_LOG");
    command
}

#[test]
fn runs_without_nook_log() {
    let output = nook().output().expect("nook should run");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
}

#[test]
fn invalid_nook_log_reports_the_value_and_its_cause() {
    let output = nook()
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
    let output = nook()
        .env("NOOK_LOG", OsString::from_vec(vec![0xff]))
        .output()
        .expect("nook should run");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("could not read NOOK_LOG"), "{stderr}");
}
