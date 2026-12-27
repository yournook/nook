use std::process::Command;

use crate::fixture::run_gate;

/// Whether `gate` passes for a task that writes each content to its file, or removes the
/// file, and what it prints. `old.rb` and `gone.rb` are there before the task.
fn run(gate: &str, changes: &[(&str, Option<&str>)]) -> (bool, String) {
    let before = [("old.rb", "old\n"), ("gone.rb", "gone\n")];
    let output = run_gate(gate, &before, changes);
    let printed = String::from_utf8(output.stdout).unwrap();
    (output.status.success(), printed)
}

#[test]
fn the_program_gets_the_files_of_the_task_that_match_and_are_still_there() {
    const PRINT: &str = changed_files!("*.rb | Gemfile", "printf ", "'[%s]'");
    for (changes, printed) in [
        (&[][..], ""),
        (&[("notes.txt", Some("x\n"))], ""),
        (&[("gone.rb", None)], ""),
        (&[("old.rb", Some("new\n"))], "[./old.rb]"),
        (
            &[
                ("-a.rb", Some("x\n")),
                ("Gemfile", Some("x\n")),
                ("a b/é c.rb", Some("x\n")),
                ("gone.rb", None),
            ],
            "[./-a.rb][./Gemfile][./a b/é c.rb]",
        ),
    ] {
        assert_eq!(
            run(PRINT, changes),
            (true, printed.to_owned()),
            "{changes:?}"
        );
    }
}

#[test]
fn the_gate_fails_if_the_program_does() {
    const FAIL: &str = changed_files!("*.rb", "false");
    assert!(run(FAIL, &[("notes.txt", Some("x\n"))]).0);
    assert!(!run(FAIL, &[("a.rb", Some("x\n"))]).0);
}

#[test]
fn the_gate_fails_without_a_diff_that_git_can_read() {
    const PASS: &str = changed_files!("*.rb", "true");
    let mut shell = Command::new("/bin/sh");
    let shell = shell.args(["-c", PASS]).env("NOOK_DIFF", "/none/task.diff");
    assert_eq!(shell.output().unwrap().status.code(), Some(1));
}
