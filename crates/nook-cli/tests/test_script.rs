//! Tests of `scripts/test-with-unwritable-home.sh`, which the gate `test` runs, with a fake `cargo`.

use std::fs;

use nook_test_support::{TempHome, write_executable};

const SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../scripts/test-with-unwritable-home.sh"
);

/// Whether the script runs the unit tests of nook-core for a task with a diff of the files `changed`.
fn runs_the_core(changed: &[&str], args: &[&str]) -> bool {
    let home = TempHome::new();
    let cargo = home.path().join("cargo");
    write_executable(&cargo, "#!/bin/sh\necho \"cargo $*\"\n");
    let diff = changed.iter().map(|file| {
        // A line of a file can look like the head of another one.
        format!("diff --git a/{file} b/{file}\n+diff --git a/x b/x\n")
    });
    let path = home.path().join("diff");
    fs::write(&path, diff.collect::<String>()).expect("the diff should be written");

    let mut script = home.command(SCRIPT);
    script.args(args).env("NOOK_DIFF", &path);
    script.env("PATH", format!("{}:/usr/bin:/bin", home.path().display()));
    let output = script.output().expect("the script should start");
    assert!(output.status.success(), "{output:?}");
    let said = String::from_utf8(output.stdout).expect("it prints text");
    let run = said.lines().last().expect("it runs cargo");
    assert!(run.contains(" nextest run "), "{said}");
    !run.contains("not (package(nook-core) and kind(lib))")
}

#[test]
fn the_unit_tests_of_the_core_are_left_out_only_if_nothing_but_the_clients_changed() {
    let clients = [
        "crates/nook-tui/src/card.rs",
        "crates/nook-cli/tests/board.rs",
        "crates/nook-client/src/lib.rs",
    ];
    assert!(!runs_the_core(&clients, &[]));
    for other in [
        "crates/nook-protocol/src/task.rs",
        "crates/nook-core/src/run.rs",
        "crates/nook-tui/Cargo.toml",
        "docs/x/crates/nook-tui/src/card.rs",
        "Cargo.lock",
    ] {
        assert!(runs_the_core(&[clients[0], other], &[]), "{other}");
        assert!(runs_the_core(&[other, clients[0]], &[]), "{other}");
    }
    assert!(runs_the_core(&[], &[]), "a diff that names nothing");
    // Somebody who names tests gets those.
    assert!(runs_the_core(&clients, &["--partition", "slice:1/3"]));
}
