//! Tests of `scripts/e2e.sh`, which checks that the parts of Nook work together. Here it runs
//! with the `nook` of this build and without a real agent.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use nook_test_support::{TempHome, fakes, stderr_of, stdout_of, write_executable};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/e2e.sh");

/// The script with its temporary files in `home`, for the program `nook`.
fn script(home: &TempHome, nook: &Path) -> Command {
    let mut script = home.command(SCRIPT);
    script
        .env("NOOK_TEST_TMP", home.path())
        .stdin(Stdio::null())
        .arg("--nook")
        .arg(nook)
        .args(["--fakes", fakes()]);
    script
}

fn nook() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_nook"))
}

/// The names of what is in the home.
fn left_in(home: &TempHome) -> Vec<String> {
    let entries = fs::read_dir(home.path()).expect("the home should be read");
    let names = entries.map(|entry| entry.expect("the entry is readable").file_name());
    names
        .map(|name| name.to_string_lossy().into_owned())
        .collect()
}

/// CI runs it in a step of its own, which shows the output with the time of each case. The
/// script itself fails if a process is left.
#[test]
#[ignore = "runs every case, which the other tests cover one by one: \
            cargo test -p nook-cli --test all e2e_script -- --ignored --nocapture"]
fn every_case_without_a_real_agent_ends_as_expected_and_nothing_is_left() {
    let home = TempHome::new();

    // CI has all that the cases need, so none may be left out there without a word.
    let status = script(&home, nook()).arg("--all").status();

    assert!(status.expect("the script should run").success());
    assert_eq!(left_in(&home), [""; 0]);
}

#[test]
fn one_case_runs_alone() {
    let home = TempHome::new();

    let output = script(&home, nook()).arg("no-hooks").output();

    let output = output.expect("the script should run");
    let said = stdout_of(&output);
    assert!(output.status.success(), "{said}{}", stderr_of(&output));
    let ended: Vec<_> = { said.lines() }
        .filter(|line| line.starts_with("ok "))
        .collect();
    assert_eq!(ended.len(), 1, "{said}");
    assert!(ended[0].ends_with("  no-hooks"), "{said}");
    assert_eq!(left_in(&home), [""; 0]);
}

#[test]
fn a_case_that_does_not_end_as_expected_fails_the_script_and_leaves_nothing() {
    let home = TempHome::new();
    let programs = TempHome::new();
    // It does what `nook` does, but nobody can approve a task.
    let broken = programs.path().join("nook");
    let text = format!(
        "#!/bin/sh\n[ \"$1 $2\" != 'task approve' ] || exit 1\nexec '{}' \"$@\"\n",
        nook().display()
    );
    write_executable(&broken, &text);

    let output = script(&home, &broken).arg("protected-file").output();

    let output = output.expect("the script should run");
    let said = stdout_of(&output);
    assert_eq!(output.status.code(), Some(1), "{said}");
    for expected in [
        "NOT OK: nook task approve exited with 0\n",
        "NOT OK: the approved task passed\n",
        "\n1 failed, in ",
    ] {
        assert!(said.contains(expected), "{said}");
    }
    assert_eq!(left_in(&home), [""; 0]);
}

/// Both cases have started processes by then that they stop themselves at their end.
#[test]
fn a_case_that_ends_in_the_middle_counts_once_and_not_also_for_what_it_had_started() {
    let home = TempHome::new();
    let programs = TempHome::new();
    // It does what `nook` does, but nobody can drop a task or see those of another machine.
    let broken = programs.path().join("nook");
    let text = format!(
        "#!/bin/sh\ncase \"$1 $2 $3\" in 'task drop '* | '--host there status') exit 1 ;; esac\n\
         exec '{}' \"$@\"\n",
        nook().display()
    );
    write_executable(&broken, &text);

    let output = script(&home, &broken).args(["removal", "ssh"]).output();

    let output = output.expect("the script should run");
    let said = stdout_of(&output);
    assert_eq!(output.status.code(), Some(1), "{said}");
    for expected in [
        "nook task drop 1 --note \"not now\"\n",
        "nook --host there status > \"$HOME/status\"\n",
        "\n2 failed, in ",
    ] {
        assert!(said.contains(expected), "{said}");
    }
    assert!(!said.contains("left running:"), "{said}");
    assert_eq!(left_in(&home), [""; 0]);
}

/// A case that this machine cannot run neither counts as passed nor hides the others, and with
/// `--all`, as in CI, it fails the script.
#[test]
fn a_case_that_is_left_out_is_named_and_does_not_count_as_passed() {
    for (all, code) in [(None, 0), (Some("--all"), 1)] {
        let home = TempHome::new();
        let mut script = script(&home, nook());
        script.args(["--sshd", "/nowhere/sshd"]).args(all);

        let output = script.args(["ssh", "no-hooks"]).output();

        let output = output.expect("the script should run");
        let said = stdout_of(&output);
        assert_eq!(output.status.code(), Some(code), "{said}");
        let why = "\nLEFT OUT      ssh: there is no /nowhere/sshd\n";
        assert!(said.contains(why), "{said}");
        let passed: Vec<_> = { said.lines() }
            .filter(|line| line.starts_with("ok "))
            .collect();
        assert_eq!(passed.len(), 1, "{said}");
        assert!(passed[0].ends_with("  no-hooks"), "{said}");
        let end = "\n1 left out, and every other case ended as expected, in ";
        assert!(said.contains(end), "{said}");
        assert_eq!(left_in(&home), [""; 0]);
    }
}

#[test]
fn a_case_that_does_not_exist_is_refused() {
    let home = TempHome::new();
    for (args, says) in [
        (
            &["push", "pull"][..],
            "error: there is no case \"pull\", only: ",
        ),
        (
            &["--claude", "issues"],
            "error: only the case push can run with the real Claude Code\n",
        ),
        (
            &["--sshd", "sshd", "ssh"],
            "error: --sshd needs an absolute path\n",
        ),
    ] {
        let output = script(&home, nook()).args(args).output();
        let output = output.expect("the script should run");
        assert_eq!(output.status.code(), Some(64), "{output:?}");
        assert!(stderr_of(&output).starts_with(says), "{output:?}");
        assert_eq!(stdout_of(&output), "");
    }
    assert_eq!(left_in(&home), [""; 0]);
}
