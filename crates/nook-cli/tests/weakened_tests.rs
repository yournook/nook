//! Tests of the signals for tests that were removed, ignored, or weakened,
//! through the binary and the daemon. They protect
//! `docs/security-model.md#what-nook-protects`, "A weakened test needs a person."

mod common;

use std::fmt::Write as _;

use common::project::{FAKE, Project};
use nook_test_support::{FakeAgent, Step, TempHome};
use serde_json::{Value, json};

const UNIT: &str = "\
pub fn add(a: u8, b: u8) -> u8 { a + b }

#[cfg(test)]
mod tests {
    #[test]
    fn adds() {
        assert_eq!(super::add(1, 2), 3);
        assert_eq!(super::add(2, 2), 4);
    }
}
";

const INTEGRATION: &str = "\
#[test]
fn starts() {
    assert!(true);
}

#[tokio::test]
async fn waits() {
    assert!(true);
}
";

/// What `nook status` says about a task that has ended.
struct Ended {
    state: Value,
    signals: Value,
    /// The details as text.
    text: String,
}

/// How a task ends whose agent is `agent`, in a repository with the files `files`.
#[track_caller]
fn run_in(files: &[(&str, &str)], agent: &FakeAgent) -> Ended {
    let home = TempHome::new();
    let _ = agent.write_to(home.path());
    let gate = "[[gate]]\nname = \"test\"\ncommand = \"true\"\n";
    let project = Project::create(home, files, &format!("{FAKE}{gate}"));

    let ended = project.output(&["run", "a prompt", "--wait"]);
    let mut task = project.details(1);

    let code = if task["state"] == "passed" { 0 } else { 6 };
    assert_eq!(ended.status.code(), Some(code), "{ended:?}");
    Ended {
        state: task["state"].take(),
        signals: task["signals"].take(),
        text: project.prints(&["status", "1"]),
    }
}

#[track_caller]
fn run(agent: &FakeAgent) -> Ended {
    let files = [("src/lib.rs", UNIT), ("tests/cli.rs", INTEGRATION)];
    run_in(&files, agent)
}

fn weakened(path: &str, line: u32, detail: &str) -> Value {
    json!({
        "kind": "test_weakened",
        "subject": { "type": "file", "path": path, "line": line },
        "detail": detail,
    })
}

/// What the agent has committed counts, and what it has not.
#[test]
fn a_removed_or_weakened_test_needs_review_and_is_named() {
    let one_assertion = UNIT.replace("        assert_eq!(super::add(2, 2), 4);\n", "");
    let agent = FakeAgent::new()
        .write("src/lib.rs", &one_assertion)
        .commit("the agent commits it")
        .step(Step::delete("tests/cli.rs"));

    let ended = run(&agent);

    let weaker = "the test tests::adds at src/lib.rs:6 has 1 assertion instead of 2";
    let expected = json!([
        weakened("src/lib.rs", 6, weaker),
        weakened(
            "tests/cli.rs",
            2,
            "the test starts was removed from tests/cli.rs:2"
        ),
        weakened(
            "tests/cli.rs",
            7,
            "the test waits was removed from tests/cli.rs:7"
        ),
    ]);
    assert_eq!(ended.signals, expected);
    assert_eq!(ended.state, "needs_review");
}

/// A test on three lines with two assertions, whose name ends in `number`.
fn numbered(number: u32) -> String {
    format!(
        "#[test]\nfn checks_{number:02}() {{\n    assert!(true); assert_eq!({number}, {number}); }}\n"
    )
}

/// An agent that moves the tests 0 to 17 of `tests/cli.rs` to nine files, two to each, and
/// `change`s the text of the file with the last two.
fn moves_18_tests(change: impl Fn(String) -> String) -> FakeAgent {
    (0..9).fold(
        FakeAgent::new().step(Step::delete("tests/cli.rs")),
        |agent, file| {
            let two = numbered(2 * file) + &numbered(2 * file + 1);
            let two = if file == 8 { change(two) } else { two };
            agent.write(&format!("tests/part_{file}.rs"), &two)
        },
    )
}

/// The name and both places of the test `number` after [`moves_18_tests`].
fn places(number: u32) -> (String, u32, String, u32) {
    let to = format!("tests/part_{}.rs", number / 2);
    let line = |above: u32| 3 * above + 2;
    let name = format!("checks_{number:02}");
    (name, line(number), to, line(number % 2))
}

/// The signal for the tests 0 to `count` that moved, and its lines in the text.
fn moved(count: u32) -> (Value, String) {
    let detail = format!("{count} tests moved to 9 other files with the same code");
    let mut text = format!("  test_weakened  {detail}\n");
    let mut tests = Vec::new();
    for (name, line, to, to_line) in (0..count).map(places) {
        let place = format!("{name} from tests/cli.rs:{line} to {to}:{to_line}");
        let _ = writeln!(text, "{:19}{place}", "");
        tests.push(json!({
            "name": name,
            "from": { "path": "tests/cli.rs", "line": line },
            "to": { "path": to, "line": to_line },
        }));
    }
    let signal = json!({
        "kind": "test_weakened",
        "subject": { "type": "moved_tests", "tests": tests },
        "detail": detail,
    });
    (signal, text)
}

#[test]
fn a_moved_test_that_lost_an_assertion_has_a_signal_of_its_own() {
    let before: String = (0..18).map(numbered).collect();
    let agent = moves_18_tests(|two| two.replace("assert_eq!(17, 17); ", ""));

    let ended = run_in(&[("tests/cli.rs", &before)], &agent);

    let (signal, lines) = moved(17);
    let detail = "the test checks_17 was removed from tests/cli.rs:53 and one with the same \
                  name added at tests/part_8.rs:5, which has 1 assertion instead of 2";
    let weaker = weakened("tests/cli.rs", 53, detail);
    assert_eq!(ended.state, "needs_review");
    assert_eq!(ended.signals, json!([weaker, signal]));
    let section = format!("\nsignals\n  test_weakened  tests/cli.rs:53: {detail}\n{lines}\n");
    assert!(ended.text.contains(&section), "{}", ended.text);
}

#[test]
fn a_change_that_weakens_no_test_passes() {
    let added_test = format!("{INTEGRATION}\n#[test]\nfn stops() {{}}\n");
    let reformatted = added_test.replace("() {\n    assert!(true);\n}", "() { assert!( true ); }");
    let added_assertion = UNIT.replace("3);\n", "3);\n        assert!(true);\n");
    let other_code = added_assertion.replace("a + b", "b + a");
    let agent = FakeAgent::new()
        .write("tests/cli.rs", &reformatted)
        .write("src/lib.rs", &other_code);

    let ended = run(&agent);

    assert_eq!(ended.signals, json!([]));
    assert_eq!(ended.state, "passed");
}

const GO: &str = "\
package add

import \"testing\"

func TestAdd(t *testing.T) {
	if got := Add(1, 2); got != 3 {
		t.Errorf(\"got %d\", got)
	}
}
";

const TESTIFY: &str = "\
package cart

import (
	\"testing\"

	\"github.com/stretchr/testify/assert\"
)

func TestTotal(t *testing.T) { assert.Equal(t, 3, Total()) }

func TestIsEmpty(t *testing.T) { assert.Empty(t, Items()) }
";

/// The tests of every language but Rust come the same way from Git to the signals.
#[test]
fn a_go_file_that_does_not_parse_does_not_hide_the_other_signals() {
    let files = [("add_test.go", GO), ("cart/cart_test.go", TESTIFY)];
    let agent = FakeAgent::new()
        .write(
            "add_test.go",
            "package add\n\nfunc TestAdd(t *testing.T) {\n",
        )
        .step(Step::delete("cart/cart_test.go"));

    let ended = run_in(&files, &agent);

    let total = "the test TestTotal was removed from cart/cart_test.go:9";
    let is_empty = "the test TestIsEmpty was removed from cart/cart_test.go:11";
    let not_compared = "the tests in add_test.go were not compared, because in the commit of the \
                        task it is not valid Go near line 3";
    assert_eq!(ended.state, "needs_review");
    let expected = json!([
        weakened("cart/cart_test.go", 9, total),
        weakened("cart/cart_test.go", 11, is_empty),
        {
            "kind": "tests_not_compared",
            "subject": { "type": "file", "path": "add_test.go" },
            "detail": not_compared,
        },
    ]);
    assert_eq!(ended.signals, expected);
    let section = format!(
        "\nsignals\n  test_weakened       cart/cart_test.go:9: {total}\n  \
         test_weakened       cart/cart_test.go:11: {is_empty}\n  \
         tests_not_compared  add_test.go: {not_compared}\n"
    );
    assert!(ended.text.contains(&section), "{}", ended.text);
}

#[test]
fn a_project_without_a_language_that_is_compared_has_no_signal() {
    let agent = FakeAgent::new().write("a_test.exs", "test \"b\" do end\n");
    let Ended { state, signals, .. } = run_in(&[("a_test.exs", "test \"a\" do end\n")], &agent);
    assert_eq!(state, "passed");
    assert_eq!(signals, json!([]));
}
