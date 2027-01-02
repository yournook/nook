use std::path::Path;

use nook_protocol::operation::{Answer, Operation, OperationEnd, Refusal};

use super::Latest;

fn command(command: &str) -> Operation {
    Operation::Command {
        command: command.to_owned(),
    }
}

fn add(latest: &mut Latest, call: &str, operation: &Operation) {
    latest.add(Some(call.to_owned()), operation, &Answer::Allow);
}

fn described(operation: &Operation) -> String {
    let mut latest = Latest::new(Path::new("/w"));
    add(&mut latest, "1", operation);
    latest.describe(false).unwrap()
}

#[test]
fn the_last_three_operations_are_named_with_how_they_ended() {
    let mut latest = Latest::new(Path::new("/w"));
    assert_eq!(latest.describe(true), None);
    let refused = Answer::Refuse(Refusal {
        reason: "It leaves the machine.".to_owned(),
        instead: "Commit it.".to_owned(),
    });
    add(&mut latest, "1", &command("first"));
    add(&mut latest, "2", &command("cargo test"));
    add(&mut latest, "3", &command("ls"));
    assert_eq!(
        latest.describe(true).unwrap(),
        "command \"ls\" (no end reported), command \"cargo test\" (no end reported), \
         command \"first\" (no end reported)"
    );
    latest.ended("1", OperationEnd::Succeeded);
    latest.ended("2", OperationEnd::Failed);
    assert_eq!(
        latest.describe(true).unwrap(),
        r#"command "ls" (no end reported), command "cargo test" (failed), command "first""#
    );
    latest.add(None, &command("git push"), &refused);
    latest.ended("3", OperationEnd::Succeeded);
    latest.ended("1", OperationEnd::Failed);
    assert_eq!(
        latest.describe(true).unwrap(),
        r#"command "git push" (refused), command "ls", command "cargo test" (failed)"#
    );
}

#[test]
fn nothing_is_said_about_the_end_if_the_agent_reports_none() {
    assert_eq!(described(&command("ls")), r#"command "ls""#);
}

#[test]
fn a_file_in_the_worktree_is_named_as_seen_from_there() {
    let edit = |paths: &[&str]| Operation::Edit {
        paths: paths.iter().map(|&path| path.to_owned()).collect(),
    };
    let read = |path: &str| Operation::Read {
        path: path.to_owned(),
    };
    for (operation, expected) in [
        (edit(&["/w/src/a.rs"]), r#"edit "src/a.rs""#),
        (edit(&["/w/a", "/x/b"]), r#"edit "a, /x/b""#),
        (read("/w/a"), r#"read "a""#),
        (read("/w"), r#"read "/w""#),
        (read("/world"), r#"read "/world""#),
    ] {
        assert_eq!(described(&operation), expected);
    }
}

#[test]
fn what_an_agent_says_stays_in_its_quotes_on_one_short_line() {
    for (said, expected) in [
        ("a\n\u{1b}[2J\tb", r#"command "a b""#),
        (r#"a" (refused)"#, r#"command "a\" (refused)""#),
        ("a\\", r#"command "a\\""#),
        ("a\u{202e}b", r#"command "a\u{202e}b""#),
        ("a\u{200b}b", r#"command "a\u{200b}b""#),
        ("e\u{301} か\u{3099}", "command \"e\u{301} か\u{3099}\""),
    ] {
        assert_eq!(described(&command(said)), expected);
    }
    let long = format!(r#"command "{}…""#, "é".repeat(100));
    assert_eq!(described(&command(&"é".repeat(101))), long);
    // Each of them takes eight characters.
    let escaped = format!(r#"command "{}…""#, r"\u{200b}".repeat(12));
    assert_eq!(described(&command(&"\u{200b}".repeat(100))), escaped);
}
