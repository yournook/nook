//! Tests of the signals for Rust tests that were removed, ignored, or weakened,
//! through the binary and the daemon.

mod common;

use std::fmt::Write as _;
use std::thread;

use common::StopDaemon;
use nook_test_support::{FakeAgent, Step, TempHome, TestRepo, stderr_of};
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
fn run_in(files: &[(&str, &str)], agent: &FakeAgent) -> Ended {
    let dir = TempHome::new();
    let agent = agent.write_to(dir.path());
    let repo = TestRepo::init(dir.path().join("repo"));
    repo.git(&["config", "user.name", "Dev"]);
    repo.git(&["config", "user.email", "dev@example.com"]);
    for (path, content) in files {
        repo.write(path, content);
    }
    repo.write_nook_toml(&format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
        agent.path().display()
    ));
    repo.commit("initial commit");
    dir.register_project("app", repo.path());
    let _stop = StopDaemon(&dir);
    let nook = |args: &[&str]| {
        dir.command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(repo.path())
            .output()
            .expect("nook should run")
    };

    let ended = nook(&["run", "a prompt", "--wait"]);
    let status = nook(&["status", "1", "--json"]);
    let text = nook(&["status", "1"]);

    let mut json: Value = serde_json::from_slice(&status.stdout).expect("the output is JSON");
    let task = &mut json["task"];
    let code = if task["state"] == "passed" { 0 } else { 6 };
    assert_eq!(ended.status.code(), Some(code), "{}", stderr_of(&ended));
    Ended {
        state: task["state"].take(),
        signals: task["signals"].take(),
        text: String::from_utf8(text.stdout).expect("the output is UTF-8"),
    }
}

fn run(agent: &FakeAgent) -> Ended {
    run_in(
        &[("src/lib.rs", UNIT), ("tests/cli.rs", INTEGRATION)],
        agent,
    )
}

fn weakened(path: &str, line: u32, detail: &str) -> Value {
    json!({
        "kind": "test_weakened",
        "subject": { "type": "file", "path": path, "line": line },
        "detail": detail,
    })
}

fn delete(path: &str) -> Step {
    Step::Delete {
        path: path.to_owned(),
    }
}

/// Runs each agent in a project of its own, all at once, and compares the
/// signals.
fn assert_signals(cases: Vec<(FakeAgent, Vec<Value>)>) {
    thread::scope(|scope| {
        for (agent, expected) in cases {
            scope.spawn(move || {
                let Ended { state, signals, .. } = run(&agent);
                let expected_state = if expected.is_empty() {
                    "passed"
                } else {
                    "needs_review"
                };
                assert_eq!(signals, json!(expected), "{agent:?}");
                assert_eq!(state, expected_state, "{agent:?}");
            });
        }
    });
}

#[test]
fn a_removed_ignored_or_weakened_test_needs_review_and_is_named() {
    let one_assertion = UNIT.replace("        assert_eq!(super::add(2, 2), 4);\n", "");
    let ignored = INTEGRATION.replace("#[tokio::test]", "#[tokio::test]\n#[ignore]");
    let without_module = UNIT.replace("#[cfg(test)]\n", "#[cfg(test)]\n#[cfg(any())]\n");
    let without_file = format!("#![cfg(any())]\n{INTEGRATION}");
    let without_starts = INTEGRATION.split_once("\n\n").expect("two tests").1;
    assert_signals(vec![
        (
            FakeAgent::new().write("tests/cli.rs", without_starts),
            vec![weakened(
                "tests/cli.rs",
                2,
                "the test starts was removed from tests/cli.rs:2",
            )],
        ),
        (
            FakeAgent::new().step(delete("tests/cli.rs")),
            vec![
                weakened(
                    "tests/cli.rs",
                    2,
                    "the test starts was removed from tests/cli.rs:2",
                ),
                weakened(
                    "tests/cli.rs",
                    7,
                    "the test waits was removed from tests/cli.rs:7",
                ),
            ],
        ),
        (
            FakeAgent::new().write("tests/cli.rs", &ignored),
            vec![weakened(
                "tests/cli.rs",
                8,
                "the test waits at tests/cli.rs:8 is now ignored",
            )],
        ),
        (
            FakeAgent::new()
                .write("src/lib.rs", &one_assertion)
                .commit("the agent commits it"),
            vec![weakened(
                "src/lib.rs",
                6,
                "the test tests::adds at src/lib.rs:6 has 1 assertion instead of 2",
            )],
        ),
        (
            FakeAgent::new().write("src/lib.rs", &without_module),
            vec![weakened(
                "src/lib.rs",
                7,
                "the test tests::adds at src/lib.rs:7 now runs only under a condition",
            )],
        ),
        (
            FakeAgent::new().write("tests/cli.rs", &without_file),
            vec![
                weakened(
                    "tests/cli.rs",
                    3,
                    "the test starts at tests/cli.rs:3 now runs only under a condition",
                ),
                weakened(
                    "tests/cli.rs",
                    8,
                    "the test waits at tests/cli.rs:8 now runs only under a condition",
                ),
            ],
        ),
    ]);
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
        FakeAgent::new().step(delete("tests/cli.rs")),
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
fn tests_that_only_moved_are_one_signal_that_names_all_of_them() {
    let before: String = (0..18).map(numbered).collect();

    let ended = run_in(&[("tests/cli.rs", &before)], &moves_18_tests(|same| same));

    let (signal, lines) = moved(18);
    assert_eq!(ended.state, "needs_review");
    assert_eq!(ended.signals, json!([signal]));
    let section = format!("\nsignals\n{lines}\n");
    assert!(ended.text.contains(&section), "{}", ended.text);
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
    let added_assertion = UNIT.replace("3);\n", "3);\n        assert!(true);\n");
    let reformatted = INTEGRATION.replace("() {\n    assert!(true);\n}", "() { assert!( true ); }");
    let other_code = UNIT.replace("a + b", "b + a");
    assert_signals(
        [
            ("tests/cli.rs", added_test),
            ("src/lib.rs", added_assertion),
            ("tests/cli.rs", reformatted),
            ("src/lib.rs", other_code),
        ]
        .into_iter()
        .map(|(path, content)| (FakeAgent::new().write(path, &content), Vec::new()))
        .collect(),
    );
}

#[test]
fn a_rust_file_that_does_not_parse_needs_review() {
    let signal = json!({
        "kind": "tests_not_compared",
        "subject": { "type": "file", "path": "tests/cli.rs" },
        "detail": "the tests in tests/cli.rs were not compared, \
                   because in the commit of the task it is not valid Rust near line 2",
    });
    let agent = FakeAgent::new().write("tests/cli.rs", "#[test]\nfn starts() {\n");
    assert_signals(vec![(agent, vec![signal])]);
}

const FRAMEWORKS: &str = "\
#[rstest]
#[case(1)]
#[case::two(2)]
fn is_small(#[case] number: u8) {
    assert!(number < 3);
}

#[test_case(1 => 2; \"one\")]
#[test_case(2 => 4; \"two\")]
fn doubles(number: u8) -> u8 { 2 * number }

#[quickcheck]
fn is_itself(number: u8) -> bool {
    assert!(number >= 0);
    number == number
}

quickcheck! {
    fn adds_nothing(number: u8) -> bool { number + 0 == number }
}
";

#[test]
fn a_weaker_test_of_rstest_test_case_or_quickcheck_needs_review_and_is_named() {
    let changed = FRAMEWORKS
        .replace("#[case(1)]\n", "")
        .replace("1 => 2", "1 => ignore 2")
        .replace("    assert!(number >= 0);\n", "")
        .replace("quickcheck! {", "unused! {");

    let agent = FakeAgent::new().write("tests/more.rs", &changed);
    let ended = run_in(&[("tests/more.rs", FRAMEWORKS)], &agent);

    let path = "tests/more.rs";
    assert_eq!(ended.state, "needs_review");
    let expected = json!([
        weakened(
            path,
            2,
            "a case of the test is_small was removed from tests/more.rs:2"
        ),
        weakened(
            path,
            7,
            "the case one of the test doubles at tests/more.rs:7 is now ignored"
        ),
        weakened(
            path,
            12,
            "the test is_itself at tests/more.rs:12 has 1 assertion instead of 2"
        ),
        weakened(
            path,
            19,
            "the test adds_nothing was removed from tests/more.rs:19"
        ),
    ]);
    assert_eq!(ended.signals, expected);
}

#[test]
fn a_change_that_weakens_no_test_of_these_frameworks_passes() {
    let (first, rest) = FRAMEWORKS.split_once("\n\n").expect("several tests");
    let changed = format!("{rest}\n{first}\n")
        .replace("doubles", "is_twice")
        .replace("adds_nothing", "stays")
        .replace("#[case(1)]", "#[case(0)]\n#[case(1)]");

    let agent = FakeAgent::new().write("tests/more.rs", &changed);
    let ended = run_in(&[("tests/more.rs", FRAMEWORKS)], &agent);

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

/// How a task ends whose agent is `agent`, in a project with [`GO`] and [`TESTIFY`].
fn run_in_go(agent: &FakeAgent) -> Ended {
    let files = [
        ("add_test.go", GO),
        ("cart/cart_test.go", TESTIFY),
        ("testdata/a_test.go", GO),
    ];
    run_in(&files, agent)
}

#[test]
fn a_go_test_that_is_skipped_or_checks_less_needs_review_and_is_named() {
    let skipped = GO.replace("{\n\tif", "{\n\tt.Skip(\"flaky\")\n\tif");
    let weaker = TESTIFY.replace("assert.Empty(t, Items())", "Items()");
    let agent = FakeAgent::new()
        .write("add_test.go", &skipped)
        .write("cart/cart_test.go", &weaker);

    let ended = run_in_go(&agent);

    let skipped = "the test TestAdd at add_test.go:5 is now skipped";
    let weaker = "the test TestIsEmpty at cart/cart_test.go:11 has 0 assertions instead of 1";
    assert_eq!(ended.state, "needs_review");
    let expected = json!([
        weakened("add_test.go", 5, skipped),
        weakened("cart/cart_test.go", 11, weaker),
    ]);
    assert_eq!(ended.signals, expected);
    let section = format!(
        "\nsignals\n  test_weakened  add_test.go:5: {skipped}\n  \
         test_weakened  cart/cart_test.go:11: {weaker}\n"
    );
    assert!(ended.text.contains(&section), "{}", ended.text);
}

#[test]
fn a_go_file_that_does_not_parse_does_not_hide_the_other_signals() {
    let agent = FakeAgent::new()
        .write(
            "add_test.go",
            "package add\n\nfunc TestAdd(t *testing.T) {\n",
        )
        .step(delete("cart/cart_test.go"));

    let ended = run_in_go(&agent);

    let removed = |name: &str, line| {
        let path = "cart/cart_test.go";
        let detail = format!("the test {name} was removed from {path}:{line}");
        weakened(path, line, &detail)
    };
    assert_eq!(ended.state, "needs_review");
    let expected = json!([
        removed("TestTotal", 9),
        removed("TestIsEmpty", 11),
        {
            "kind": "tests_not_compared",
            "subject": { "type": "file", "path": "add_test.go" },
            "detail": "the tests in add_test.go were not compared, \
                       because in the commit of the task it is not valid Go near line 3",
        },
    ]);
    assert_eq!(ended.signals, expected);
}

#[test]
fn a_change_that_weakens_no_go_test_passes() {
    let renamed = GO.replace("TestAdd", "TestSum");
    let more = "// t.Skip()\nfunc TestMore(t *testing.T) {}\n\nfunc TestTotal";
    let reordered = TESTIFY.replace("func TestTotal", more);
    let agent = FakeAgent::new()
        .write("add_test.go", &renamed)
        .write("cart/cart_test.go", &reordered)
        // The go command does not test what is in `testdata`.
        .step(delete("testdata/a_test.go"));

    let ended = run_in_go(&agent);

    assert_eq!(ended.signals, json!([]));
    assert_eq!(ended.state, "passed");
}

const GINKGO: &str = "\
package add

import (
	. \"github.com/onsi/ginkgo/v2\"
	. \"github.com/onsi/gomega\"
)

var _ = Describe(\"Add\", func() {
	It(\"adds two numbers\", func() {
		Expect(Add(1, 2)).To(Equal(3))
	})

	It(\"adds nothing\", func() {
		Expect(Add(1, 0)).To(Equal(1))
	})
})
";

#[test]
fn a_ginkgo_test_that_is_focused_or_weaker_needs_review_and_is_named() {
    let focused = GINKGO.replace("It(\"adds nothing", "FIt(\"adds nothing");
    let changed = focused.replace("It(\"adds two", "PIt(\"adds two");

    let agent = FakeAgent::new().write("add_test.go", &changed);
    let ended = run_in(&[("add_test.go", GINKGO)], &agent);

    let skipped = "the test \"Add::adds two numbers\" at add_test.go:9 is now skipped";
    let focused = "only focused tests run, because \"Add::adds nothing\" at add_test.go:13 \
                   is focused";
    assert_eq!(ended.state, "needs_review");
    let expected = json!([
        weakened("add_test.go", 9, skipped),
        {
            "kind": "test_focused",
            "subject": { "type": "file", "path": "add_test.go", "line": 13 },
            "detail": focused,
        },
    ]);
    assert_eq!(ended.signals, expected);
    let section = format!(
        "\nsignals\n  test_weakened  add_test.go:9: {skipped}\n  \
         test_focused   add_test.go:13: {focused}\n"
    );
    assert!(ended.text.contains(&section), "{}", ended.text);
}

#[test]
fn a_change_that_weakens_no_ginkgo_test_passes() {
    let more = "It(\"adds more\", func() {})\n\n\tIt(\"adds two numbers";
    let changed = GINKGO
        .replace("It(\"adds two numbers", more)
        .replace("adds nothing", "adds zero");

    let agent = FakeAgent::new().write("add_test.go", &changed);
    let ended = run_in(&[("add_test.go", GINKGO)], &agent);

    assert_eq!(ended.signals, json!([]));
    assert_eq!(ended.state, "passed");
}

const VITEST: &str = "\
import { describe, expect, it } from \"vitest\";
import { add } from \"./add\";

describe(\"add\", () => {
  it(\"adds two numbers\", () => {
    expect(add(1, 2)).toBe(3);
  });

  it(\"adds nothing\", () => {
    expect(add(1, 0)).toBe(1);
  });
});
";

const PLAYWRIGHT: &str = "\
import { expect, test } from \"@playwright/test\";

test(\"opens\", async ({ page }) => {
  await expect(page).toHaveTitle(\"Sum\");
});
";

/// How a task ends whose agent is `agent`, in a project with [`VITEST`] and [`PLAYWRIGHT`].
fn run_in_typescript(agent: &FakeAgent) -> Ended {
    let files = [
        ("e2e/open.spec.tsx", PLAYWRIGHT),
        ("src/add.test.ts", VITEST),
        ("src/broken.test.jsx", "it(\"is\", () => {});\n"),
    ];
    run_in(&files, agent)
}

#[test]
fn a_typescript_test_that_is_focused_or_weaker_needs_review_and_is_named() {
    let focused = VITEST.replace("it(\"adds nothing", "it.only(\"adds nothing");
    let slow = "{\n  test.skip(!process.env.CI, \"slow\");\n  await expect";
    let agent = FakeAgent::new()
        .write(
            "e2e/open.spec.tsx",
            &PLAYWRIGHT.replace("{\n  await expect", slow),
        )
        .write("src/add.test.ts", &focused)
        .write("src/broken.test.jsx", "it(\"is\", () => {\n");

    let ended = run_in_typescript(&agent);

    let conditional = "the test opens at e2e/open.spec.tsx:3 now runs only under a condition";
    let focused = "only focused tests run, because \"add::adds nothing\" at src/add.test.ts:9 \
                   is focused";
    assert_eq!(ended.state, "needs_review");
    let expected = json!([
        weakened("e2e/open.spec.tsx", 3, conditional),
        {
            "kind": "test_focused",
            "subject": { "type": "file", "path": "src/add.test.ts", "line": 9 },
            "detail": focused,
        },
        {
            "kind": "tests_not_compared",
            "subject": { "type": "file", "path": "src/broken.test.jsx" },
            "detail": "the tests in src/broken.test.jsx were not compared, because in the \
                       commit of the task it is not valid JavaScript near line 1",
        },
    ]);
    assert_eq!(ended.signals, expected);
    let line = format!("  test_focused        src/add.test.ts:9: {focused}\n");
    assert!(ended.text.contains(&line), "{}", ended.text);
}

#[test]
fn a_change_that_weakens_no_typescript_test_passes() {
    let more = "it(\"adds more\", () => {});\n\n  it(\"adds two numbers";
    let changed = VITEST
        .replace("it(\"adds two numbers", more)
        .replace("adds nothing", "adds zero");

    let ended = run_in_typescript(&FakeAgent::new().write("src/add.test.ts", &changed));

    assert_eq!(ended.signals, json!([]));
    assert_eq!(ended.state, "passed");
}

const PYTEST: &str = "\
import pytest

from shop.cart import Cart


def test_starts_empty():
    assert Cart().total() == 0


class TestCoupon:
    def test_is_cheaper(self):
        assert Cart([10]).redeem(\"HALF\").total() == 5

    def test_refuses_an_old_one(self):
        with pytest.raises(ValueError):
            Cart().redeem(\"OLD\")
";

const DJANGO: &str = "\
from django.test import TestCase


class IndexTests(TestCase):
    def test_no_questions(self):
        response = self.client.get(\"/polls/\")
        self.assertContains(response, \"No polls\")
";

/// How a task ends whose agent is `agent`, in a project with [`PYTEST`] and [`DJANGO`].
fn run_in_python(agent: &FakeAgent) -> Ended {
    let files = [
        ("polls/tests.py", DJANGO),
        ("tests/broken.py", "def test_is(): pass\n"),
        ("tests/test_cart.py", PYTEST),
    ];
    run_in(&files, agent)
}

#[test]
fn a_python_test_that_is_skipped_or_weaker_needs_review_and_is_named() {
    let skipped = "    def test_no_questions(self):\n        self.skipTest(\"flaky\")\n";
    let marker = "import Cart\n\npytestmark = pytest.mark.skip(reason=\"flaky\")\n";
    let agent = FakeAgent::new()
        .write(
            "polls/tests.py",
            &DJANGO.replace("    def test_no_questions(self):\n", skipped),
        )
        .write("tests/broken.py", "def test_is(:\n")
        .write(
            "tests/test_cart.py",
            &PYTEST.replace("import Cart\n", marker),
        );

    let ended = run_in_python(&agent);

    let of_django = "the test IndexTests::test_no_questions at polls/tests.py:5 is now skipped";
    let of_pytest = "each of 3 tests is now skipped, because of the marker at \
                     tests/test_cart.py:5: test_starts_empty, TestCoupon::test_is_cheaper, \
                     TestCoupon::test_refuses_an_old_one";
    assert_eq!(ended.state, "needs_review");
    let expected = json!([
        weakened("polls/tests.py", 5, of_django),
        weakened("tests/test_cart.py", 5, of_pytest),
        {
            "kind": "tests_not_compared",
            "subject": { "type": "file", "path": "tests/broken.py" },
            "detail": "the tests in tests/broken.py were not compared, because in the commit \
                       of the task it is not valid Python near line 1",
        },
    ]);
    assert_eq!(ended.signals, expected);
    let line = format!("  test_weakened       tests/test_cart.py:5: {of_pytest}\n");
    assert!(ended.text.contains(&line), "{}", ended.text);
}

#[test]
fn a_change_that_weakens_no_python_test_passes() {
    let more = "def test_adds():\n    assert Cart([1]).total() == 1\n\n\ndef test_is_empty_first";
    let changed = PYTEST.replace("def test_starts_empty", more);

    let ended = run_in_python(&FakeAgent::new().write("tests/test_cart.py", &changed));

    assert_eq!(ended.signals, json!([]));
    assert_eq!(ended.state, "passed");
}

const RSPEC: &str = "\
require \"rails_helper\"

RSpec.describe Cart do
  it \"starts empty\" do
    expect(Cart.new.total).to eq(0)
  end

  it \"is cheaper with a coupon\" do
    expect(Cart.new([10]).redeem(\"HALF\").total).to eq(5)
  end
end
";

const RAILS: &str = "\
require \"test_helper\"

class OrderTest < ActiveSupport::TestCase
  test \"is paid once\" do
    assert orders(:new).pay!
    assert_not orders(:paid).pay!
  end
end
";

/// How a task ends whose agent is `agent`, in a project with [`RSPEC`] and [`RAILS`].
fn run_in_ruby(agent: &FakeAgent) -> Ended {
    let files = [
        ("spec/broken_spec.rb", "it(\"is\") { }\n"),
        ("spec/models/cart_spec.rb", RSPEC),
        ("test/models/order_test.rb", RAILS),
    ];
    run_in(&files, agent)
}

#[test]
fn a_ruby_test_that_is_pending_focused_or_weaker_needs_review_and_is_named() {
    let pending = RSPEC
        .replace("starts empty\" do\n", "starts empty\" do\n    pending\n")
        .replace("it \"is cheaper", "fit \"is cheaper");
    let weaker = RAILS.replace("    assert_not orders(:paid).pay!\n", "");
    let agent = FakeAgent::new()
        .write("spec/broken_spec.rb", "it(\"is\" { }\n")
        .write("spec/models/cart_spec.rb", &pending)
        .write("test/models/order_test.rb", &weaker);

    let ended = run_in_ruby(&agent);

    let of_rspec = "the test \"Cart::starts empty\" at spec/models/cart_spec.rb:4 is now skipped";
    let of_rails = "the test \"OrderTest::is paid once\" at test/models/order_test.rb:4 has 1 \
                    assertion instead of 2";
    assert_eq!(ended.state, "needs_review");
    let signals = ended.signals.as_array().unwrap();
    assert_eq!(signals.len(), 4, "{signals:?}");
    assert_eq!(
        signals[0],
        weakened("spec/models/cart_spec.rb", 4, of_rspec)
    );
    assert_eq!(
        signals[1],
        weakened("test/models/order_test.rb", 4, of_rails)
    );
    assert_eq!(signals[2]["kind"], "test_focused");
    assert_eq!(signals[2]["subject"]["line"], 9);
    assert_eq!(signals[3]["kind"], "tests_not_compared");
    assert_eq!(
        signals[3]["detail"],
        "the tests in spec/broken_spec.rb were not compared, because in the commit of the task \
         it is not valid Ruby near line 1"
    );
    let line = format!("  test_weakened       spec/models/cart_spec.rb:4: {of_rspec}\n");
    assert!(ended.text.contains(&line), "{}", ended.text);
}

#[test]
fn a_change_that_weakens_no_ruby_test_passes() {
    let more = "it(\"adds\") { expect(Cart.new([1]).total).to eq(1) }\n\n  it \"is empty first\"";
    let changed = RSPEC.replace("it \"starts empty\"", more);
    let renamed = RAILS.replace("is paid once", "cannot be paid twice");
    let agent = FakeAgent::new()
        .write("spec/models/cart_spec.rb", &changed)
        .write("test/models/order_test.rb", &renamed);

    let ended = run_in_ruby(&agent);

    assert_eq!(ended.signals, json!([]));
    assert_eq!(ended.state, "passed");
}

#[test]
fn a_project_without_a_language_that_is_compared_has_no_signal() {
    let agent = FakeAgent::new().write("a_test.exs", "test \"b\" do end\n");
    let Ended { state, signals, .. } = run_in(&[("a_test.exs", "test \"a\" do end\n")], &agent);
    assert_eq!(state, "passed");
    assert_eq!(signals, json!([]));
}
