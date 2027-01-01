//! Where nook has its data, and that a build for developers, as in every test, leaves the
//! installed nook alone. The rules are in `paths/data_dir.rs` of `nook-protocol`.

mod common;

use std::fs;

use common::project::{NOOK, Project};
use nook_test_support::{TempHome, stderr_of, stdout_of};

/// Without `HOME`, the home is that of whoever runs the tests. If this fails, it has read one file
/// there, and no other command would be as harmless.
#[test]
fn a_build_for_developers_reads_nothing_of_the_nook_that_a_person_uses() {
    let mut nook = TempHome::new().command(NOOK);
    nook.env_remove("HOME").args(["ui", "--check"]);

    let output = nook.output().expect("nook should run");

    assert_eq!(output.status.code(), Some(1), "{}", stdout_of(&output));
    assert_eq!(stdout_of(&output), "");
    let error = stderr_of(&output);
    assert!(
        error.contains("this nook is a build for developers"),
        "{error}"
    );
    assert!(
        error.contains("set NOOK_DATA_DIR to another directory"),
        "{error}"
    );
}

#[test]
fn a_daemon_and_its_agents_use_the_directory_that_the_variable_names() {
    let home = TempHome::new();
    let other = home.path().join("other");
    fs::create_dir(&other).expect("the directory should be created");
    let data_dir = home.nook_dir();
    let asks = format!("'{NOOK}' status 1 --json > \"$HOME/seen\"; '{NOOK}' --version");
    let settings = format!(
        "[[agent]]\nname = \"asks\"\ncommand = \"/bin/sh\"\nargs = ['-c', '''{asks}''', '{{prompt}}']\n"
    );
    let mut project = Project::create(home, &[], &settings);
    project.env = vec![
        ("HOME", other.display().to_string()),
        ("NOOK_DATA_DIR", data_dir.display().to_string()),
    ];

    project.nook(&["run", "ask"], 0);
    project.wait_until_ended(1);

    let seen = fs::read_to_string(other.join("seen")).expect("the agent should have asked");
    assert!(seen.contains("\"state\": \"running\""), "{seen}");
    assert!(!other.join(".nook").exists());
    let log = fs::read_to_string(data_dir.join("daemon.log")).expect("the daemon has a log");
    let says = env!("NOOK_SAYS_VERSION");
    assert!(log.contains(says), "{says}: {log}");
}
