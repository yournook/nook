use std::fs;

use nook_test_support::TempHome;

use super::{LONGEST, TestOutput, ran_no_test};
use crate::records::task_log::{self, Step};

fn says_no_test_ran(output: &str) -> bool {
    let mut read = TestOutput::default();
    read.read(output);
    read.ran_no_test()
}

const UNIT: &str = "     Running unittests src/lib.rs (target/debug/deps/z-0179e246a1949400)\n";
const DOC: &str = "   Doc-tests z\n";
const EMPTY: &str = "\nrunning 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 0.00s\n";
const ONE: &str = "\nrunning 1 test\ntest a ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
const IGNORED: &str = "\nrunning 1 test\ntest b ... ignored\n\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 1 filtered out; finished in 0.00s\n";

#[test]
fn cargo_ran_no_test_if_every_test_binary_says_so() {
    let nextest = "     Summary [   0.013s] 1 test run: 1 passed, 1 skipped\n";
    let colored = "\x1b[1m\x1b[92m     Running\x1b[0m unittests src/lib.rs (target/debug/z)\n\
                   test result: \x1b[32mok\x1b(B\x1b[m. 0 passed; 0 failed; 0 ignored; 0 measured; \
                   2 filtered out; finished in 0.00s\n";
    let cucumber = "     Running tests/cucumber.rs (target/debug/deps/cucumber-1)\n\
                    [Summary]\n3 scenarios (3 ok)\n";
    for (lines, none) in [
        (&[UNIT, EMPTY][..], true),
        (&[UNIT, IGNORED], true),
        (&[UNIT, UNIT, DOC, EMPTY, EMPTY, EMPTY], true),
        (&[colored], true),
        (&[UNIT, EMPTY, UNIT, ONE, DOC, EMPTY], false),
        // The doctests of a crate that has none, alone and after the other tests.
        (&[DOC, EMPTY], false),
        (&[nextest, DOC, EMPTY], false),
        // A harness that Nook does not know.
        (&[UNIT, EMPTY, cucumber], false),
        (&[UNIT, EMPTY, cucumber, DOC, EMPTY], false),
        (&["    Finished `dev` profile in 0.06s\n"], false),
        (&[], false),
    ] {
        assert_eq!(says_no_test_ran(&lines.concat()), none, "{lines:?}");
    }
}

/// What the runners printed: Go as in `cmd/go/internal/test/test.go`, the others when they ran.
#[test]
fn every_other_runner_says_in_its_own_words_that_it_ran_no_test() {
    for (none, some) in [
        // Go
        (
            "?   \ta.b/c\t[no test files]\n",
            "?   \ta.b/c\t[no test files]\nok  \ta.b/d\t0.011s\n",
        ),
        (
            "ok  \ta.b/c\t(cached)\tcoverage: 0.0% of statements [no tests to run]\n",
            "ok  \ta.b/c\t(cached)\tcoverage: 9.1% of statements\n",
        ),
        // unittest and Django
        (
            "Ran 0 tests in 0.000s\n\nNO TESTS RAN\n",
            "Ran 1 test in 0.000s\n\nOK\n",
        ),
        // pytest
        (
            "======= 1 skipped, 1 deselected in 0.01s =======\n",
            "======= 1 passed, 1 skipped in 0.01s =======\n",
        ),
        ("2 skipped, 1 warning in 0.01s\n", "2 xfailed in 0.01s\n"),
        // RSpec
        (
            "0 examples, 0 failures\n",
            "2 examples, 0 failures, 1 pending\n",
        ),
        ("0 examples, 0 failures\n", "1 example, 0 failures\n"),
        (
            "0 examples, 0 failures\n",
            "1 example, 0 failures, 1 pending\n",
        ),
        // Minitest and Rails
        (
            "0 runs, 0 assertions, 0 failures, 0 errors, 0 skips\n",
            "2 runs, 1 assertions, 0 failures, 0 errors, 1 skips\n",
        ),
        // test-unit
        (
            "1 tests, 0 assertions, 0 failures, 0 errors, 0 pendings, 1 omissions, 0 notifications\n0% passed\n",
            "2 tests, 1 assertions, 0 failures, 0 errors, 0 pendings, 1 omissions, 0 notifications\n100% passed\n",
        ),
        // Jest
        (
            "Test Suites: 1 skipped, 0 of 1 total\nTests:       2 skipped, 2 total\n",
            "Test Suites: 1 passed, 1 total\nTests:       1 skipped, 1 passed, 2 total\n",
        ),
        // Vitest
        (
            " Test Files  1 skipped (1)\n      Tests  2 skipped | 1 todo (3)\n",
            " Test Files  1 passed (1)\n      Tests  1 passed | 1 skipped (2)\n",
        ),
        // Mocha
        ("  0 passing (17ms)\n  1 pending\n", "  1 passing (77ms)\n"),
        // The test runner of Node
        (
            "ℹ tests 1\nℹ pass 0\nℹ fail 0\nℹ skipped 1\nℹ todo 0\n",
            "ℹ tests 2\nℹ pass 1\nℹ fail 0\nℹ skipped 1\nℹ todo 0\n",
        ),
        (
            "# tests 1\n# pass 0\n# skipped 1\n",
            "# tests 1\n# pass 0\n# todo 1\n",
        ),
    ] {
        assert!(says_no_test_ran(none), "{none}");
        // As a script says it.
        assert!(says_no_test_ran(&["Running the tests\n", none].concat()));
        assert!(!says_no_test_ran(some), "{some}");
        assert!(!says_no_test_ran(&[none, some].concat()), "{some}");
        assert!(!says_no_test_ran(&[none, UNIT, ONE].concat()), "{none}");
    }
}

#[test]
fn text_that_only_looks_like_a_runner_says_nothing() {
    for text in [
        "✔ 0 passing\n",
        "0 passing\n",
        "0 passing yet\n",
        "0 passing (yet\n",
        "a.b/c has [no test files]\n",
        "it says 0 examples, 0 failures\n",
        "# pass 0 to skip it\n",
        "1 example, 0 failures, 1 pending\n",
        "Tests:       0 total\n",
        "3 files left unchanged in 0.01s\n",
    ] {
        assert!(!says_no_test_ran(text), "{text}");
    }
}

#[test]
fn both_files_of_a_log_are_read_and_nothing_is_said_about_a_long_one() {
    let home = TempHome::new();
    let files = task_log::log_of(home.path(), Step::Check(1));
    let long = |more| {
        let room = usize::try_from(LONGEST).unwrap() - EMPTY.len();
        format!("{}{EMPTY}", "\n".repeat(room + more))
    };
    fs::write(&files.stderr, [b"\xff\n", UNIT.as_bytes()].concat()).unwrap();
    for (stdout, none) in [(long(0), true), (long(1), false)] {
        fs::write(&files.stdout, stdout).unwrap();
        assert_eq!(ran_no_test(&files).unwrap(), none);
    }
}
