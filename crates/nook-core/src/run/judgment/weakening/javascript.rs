//! The changes to the test files of JavaScript and TypeScript, for each framework.

use nook_protocol::event::SignalKind;

use super::go::{CONDITIONAL, FEWER, REMOVED, Row, SKIPPED, check_rows, ends, first, nothing, put};
use super::{Change, blocks, found, lines, to_the_end};

/// A file of `tests/fixtures/weakening/javascript/`. All of them were written for this test,
/// in the style of real ones.
macro_rules! file {
    ($path:literal) => {
        &[(
            $path,
            include_str!(concat!(
                "../../../../tests/fixtures/weakening/javascript/",
                $path
            )),
        )]
    };
}

type Says = (SignalKind, &'static str);

const FOCUSED: Says = (SignalKind::TestFocused, "is focused");
const UNREAD: Says = (SignalKind::TestsNotCompared, "Script near line");

fn starts(line: &str, starts: &[&str]) -> bool {
    let line = line.trim_start();
    starts.iter().any(|start| line.starts_with(start))
}

fn is_test(line: &str) -> bool {
    starts(line, &["it(", "it.each(", "test("])
}

fn is_group(line: &str) -> bool {
    starts(line, &["describe(", "context(", "test.describe("])
}

fn is_any(line: &str) -> bool {
    is_test(line) || is_group(line)
}

/// Jest and Jasmine have `fit` and `fdescribe`, but no `ftest`.
fn has_f(line: &str) -> bool {
    starts(line, &["it", "describe("])
}

/// Whether a test has a name in quotes and no rows.
fn is_plain(line: &str) -> bool {
    starts(line, &["it(\"", "test(\""])
}

fn is_before(line: &str) -> bool {
    starts(line, &["before(", "test.beforeEach("])
}

fn is_compared(line: &str) -> bool {
    starts(line, &["expect(", "await expect("])
}

fn is_count(line: &str) -> bool {
    starts(line, &["expect.assertions("])
}

fn is_assertion(line: &str) -> bool {
    let line = line.trim_start().trim_start_matches("await ");
    starts(line, &["expect", "assert", "t.assert"])
        || line.contains(".should.")
        || line.contains(".should(\"")
}

/// What puts `word` after the name of the function, such as `.only`.
fn mark(word: &'static str) -> impl Fn(&str) -> String {
    move |line| {
        let indent = line.len() - line.trim_start().len();
        let name = if starts(line, &["test.describe"]) {
            "test.describe".len()
        } else {
            line[indent..].find(['(', '.']).expect("a call")
        };
        let (name, rest) = line.split_at(indent + name);
        format!("{name}{word}{rest}")
    }
}

/// What puts `letter` before the name of the function.
fn letter(letter: char) -> impl Fn(&str) -> String {
    move |line| {
        let call = line.trim_start();
        let indent = line.strip_suffix(call).expect("the end");
        format!("{indent}{letter}{call}")
    }
}

/// Leaves only `test("name")` of a test, with `word` after the name of the function.
fn only_the_name(word: &'static str) -> impl Fn(&[&str]) -> String {
    move |lines| {
        let (name, _) = lines[0].split_once("\", ").expect("a name and a function");
        mark(word)(&format!("{name}\");\n"))
    }
}

/// Takes away what a value is compared with.
fn without_matcher(line: &str) -> String {
    let start = line.find("expect(").expect("a comparison") + "expect".len();
    let mut open = 0;
    let end = line[start..].find(|c| {
        open += i32::from(c == '(') - i32::from(c == ')');
        open == 0
    });
    format!(
        "{};\n",
        &line[..=start + end.expect("the end of the value")]
    )
}

fn renamed(line: &str) -> String {
    let at = ["(\"", "(`"].iter().filter_map(|quote| line.find(quote));
    let (before, name) = line.split_at(at.min().expect("a name") + 2);
    format!("{before}now {name}")
}

/// Makes the changes that every framework has to the file with so many `tests`, `groups`,
/// and `assertions`, and those of `weaker` and `harmless`, and checks the signals.
fn check(
    files: &'static [(&'static str, &'static str)],
    [tests, groups, assertions]: [usize; 3],
    weaker: Vec<Row>,
    harmless: Vec<(&'static str, Change)>,
) {
    let commented = |lines: &[&str]| format!("/*{}*/\n", lines.concat());
    let in_an_if = |lines: &[&str]| format!("if (process.env.CI) {{\n{}}}\n", lines.concat());
    let no_assertion = lines(is_assertion, |_| String::new());
    let commented_assertion = lines(is_assertion, |line| format!("//{line}"));
    let cut_off = |content: &str| {
        let end = content.trim_end().rfind('\n').expect("several lines");
        vec![content[..end].to_owned()]
    };
    let any = tests + groups;
    let mut all: Vec<Row> = vec![
        ("test gone", tests, REMOVED, blocks(is_test, ends, nothing)),
        (
            "group gone",
            groups,
            REMOVED,
            blocks(is_group, ends, nothing),
        ),
        (
            "test in a comment",
            tests,
            REMOVED,
            blocks(is_test, ends, commented),
        ),
        (".skip", any, SKIPPED, lines(is_any, mark(".skip"))),
        (".only", any, FOCUSED, lines(is_any, mark(".only"))),
        ("in an if", any, CONDITIONAL, blocks(is_any, ends, in_an_if)),
        ("assertion gone", assertions, FEWER, no_assertion),
        (
            "assertion in a comment",
            assertions,
            FEWER,
            commented_assertion,
        ),
        ("end of the file gone", 1, UNREAD, Box::new(cut_off)),
    ];
    all.extend(weaker);

    let more = |line: &str| format!("it(\"does more\", () => {{ expect(1).toBe(1); }});\n{line}");
    let other_spaces = |content: &str| vec![content.replace("  ", "    ")];
    let mut none: Vec<(&'static str, Change)> = vec![
        ("renamed", lines(is_any, renamed)),
        ("test moved in the file", to_the_end(is_test, ends)),
        ("test added", lines(is_any, more)),
        (
            "assertion added",
            lines(is_test, first("expect(1).toBe(1);")),
        ),
        (
            "skip in a comment",
            lines(is_test, first("// this.skip(); t.skip();")),
        ),
        ("other spaces", Box::new(other_spaces)),
    ];
    none.extend(harmless);
    check_rows(files, all, none);
}

#[test]
fn every_way_to_weaken_or_focus_a_test_of_jest_gives_a_signal() {
    let fewer = lines(is_count, put("(1)", "(2)"));
    let weaker = vec![
        ("x", 7, SKIPPED, lines(is_any, letter('x'))),
        ("f", 6, FOCUSED, lines(has_f, letter('f'))),
        (
            ".todo",
            3,
            SKIPPED,
            blocks(is_plain, ends, only_the_name(".todo")),
        ),
        (".failing", 5, CONDITIONAL, lines(is_test, mark(".failing"))),
        ("fewer expect.assertions", 1, FEWER, fewer),
        (
            "matcher gone",
            7,
            FEWER,
            lines(is_compared, without_matcher),
        ),
    ];
    let one_row = put("[[1, 3]]", "[[1, 3], [2, 6], [0, 0]]");
    let harmless: Vec<(_, Change)> = vec![
        // Rows are only data, as in a table of Go.
        (
            "fewer rows",
            lines(|line| line.contains("it.each("), one_row),
        ),
        (".concurrent", lines(is_test, mark(".concurrent"))),
        ("more expect.assertions", lines(is_count, put("(3)", "(2)"))),
    ];
    check(file!("cart.test.js"), [5, 2, 8], weaker, harmless);
}

#[test]
fn every_way_to_weaken_or_focus_a_test_of_vitest_gives_a_signal() {
    let skip_slow = lines(is_test, first("if (isSlow) { ctx.skip(); }"));
    let weaker = vec![
        (
            ".skipIf",
            5,
            CONDITIONAL,
            lines(is_any, mark(".skipIf(isSlow)")),
        ),
        (
            ".runIf",
            5,
            CONDITIONAL,
            lines(is_any, mark(".runIf(isFast)")),
        ),
        ("ctx.skip", 4, SKIPPED, lines(is_test, first("ctx.skip();"))),
        ("ctx.skip in an if", 4, CONDITIONAL, skip_slow),
        (".fails", 4, CONDITIONAL, lines(is_test, mark(".fails"))),
        (
            ".todo",
            3,
            SKIPPED,
            blocks(is_plain, ends, only_the_name(".todo")),
        ),
    ];
    check(file!("Button.test.tsx"), [4, 1, 5], weaker, Vec::new());
}

#[test]
fn every_way_to_weaken_or_focus_a_test_of_mocha_gives_a_signal() {
    let skip_slow = lines(is_test, first("if (isSlow()) { this.skip(); }"));
    let weaker = vec![
        ("x", 5, SKIPPED, lines(is_any, letter('x'))),
        (
            "this.skip",
            3,
            SKIPPED,
            lines(is_test, first("this.skip();")),
        ),
        ("this.skip in an if", 3, CONDITIONAL, skip_slow),
        (
            "skip before all",
            1,
            SKIPPED,
            lines(is_before, first("this.skip();")),
        ),
        (
            "no function",
            3,
            SKIPPED,
            blocks(is_plain, ends, only_the_name("")),
        ),
        (
            "matcher gone",
            3,
            FEWER,
            lines(is_compared, without_matcher),
        ),
    ];
    check(file!("test/api.js"), [3, 2, 6], weaker, Vec::new());
}

#[test]
fn every_way_to_weaken_or_focus_a_test_of_jasmine_gives_a_signal() {
    let weaker = vec![
        ("x", 5, SKIPPED, lines(is_any, letter('x'))),
        ("f", 5, FOCUSED, lines(has_f, letter('f'))),
        (
            "pending",
            3,
            SKIPPED,
            lines(is_test, first("pending(\"slow\");")),
        ),
        (
            "matcher gone",
            3,
            FEWER,
            lines(is_compared, without_matcher),
        ),
    ];
    check(file!("player.spec.ts"), [3, 2, 4], weaker, Vec::new());
}

#[test]
fn every_way_to_weaken_or_focus_a_test_of_node_gives_a_signal() {
    let option = |option| lines(is_test, put(option, "\", "));
    let weaker = vec![
        ("skip: true", 4, SKIPPED, option("\", { skip: true }, ")),
        ("skip: why", 4, SKIPPED, option("\", { skip: \"slow\" }, ")),
        ("todo: true", 4, SKIPPED, option("\", { todo: true }, ")),
        (
            "skip: slow",
            4,
            CONDITIONAL,
            option("\", { skip: isSlow }, "),
        ),
        ("only: true", 4, FOCUSED, option("\", { only: true }, ")),
        ("t.skip", 4, SKIPPED, lines(is_test, first("t.skip();"))),
    ];
    let harmless = vec![("option added", option("\", { timeout: 9 }, "))];
    check(file!("parse.test.mjs"), [4, 1, 6], weaker, harmless);
}

#[test]
fn every_way_to_weaken_or_focus_a_test_of_playwright_gives_a_signal() {
    let mobile = lines(is_test, first("test.skip(isMobile, \"no mouse\");"));
    let mobile_file = lines(
        |line| line.starts_with("test.describe("),
        |line| format!("test.skip(({{ isMobile }}) => isMobile, \"no mouse\");\n{line}"),
    );
    let weaker = vec![
        (".fixme", 4, SKIPPED, lines(is_any, mark(".fixme"))),
        (
            "test.fixme in it",
            3,
            SKIPPED,
            lines(is_test, first("test.fixme();")),
        ),
        (
            "test.skip in it",
            3,
            SKIPPED,
            lines(is_test, first("test.skip();")),
        ),
        ("test.skip(condition)", 3, CONDITIONAL, mobile),
        (
            "test.skip(condition) of the file",
            1,
            CONDITIONAL,
            mobile_file,
        ),
        (
            "skip before each",
            1,
            SKIPPED,
            lines(is_before, first("test.skip();")),
        ),
        (
            "matcher gone",
            4,
            FEWER,
            lines(is_compared, without_matcher),
        ),
    ];
    check(file!("tests/login.spec.ts"), [3, 1, 4], weaker, Vec::new());
}

#[test]
fn every_way_to_weaken_or_focus_a_test_of_cypress_gives_a_signal() {
    let weaker = vec![("x", 3, SKIPPED, lines(is_any, letter('x')))];
    check(
        file!("cypress/e2e/search.cy.js"),
        [2, 1, 3],
        weaker,
        Vec::new(),
    );
}

#[test]
fn tests_whose_name_is_a_variable_are_told_apart_by_their_code_and_then_by_their_place() {
    let test = |code: &str, assertions: usize| {
        let assertions = "expect(a).toBe(b); ".repeat(assertions);
        format!("it(name, () => {{ {code}(); {assertions}}});\n")
    };
    let (one, three) = (test("one", 1), test("three", 3));
    let skipped = |test: &str| test.replace("it(", "it.skip(");
    let unsure = "the test name at a.test.js:2 may show less than before, because its code \
                  changed and it cannot be told from another test with the same name that shows less";
    for (before, after, details) in [
        ([&one, &three], [&three, &one], &[][..]),
        (
            [&one, &three],
            [&three, &skipped(&one)],
            &["the test name at a.test.js:2 is now skipped"],
        ),
        (
            [&one, &one],
            [&skipped(&one), &one],
            &["the test name at a.test.js:1 is now skipped"],
        ),
        (
            [&one, &three],
            [&test("other", 2), &one],
            &["the test name at a.test.js:1 has 2 assertions instead of 3"],
        ),
        (
            [&one, &three],
            [&three, &String::new()],
            &["the test name was removed from a.test.js:1"],
        ),
        // Both have other code, so only their places tell which is which.
        ([&one, &one], [&test("two", 1), &test("four", 1)], &[]),
        (
            [&one, &three],
            [&test("two", 1), &test("four", 3)],
            &[unsure],
        ),
    ] {
        let [before, after] = [before, after].map(|[first, second]| format!("{first}{second}"));
        let signals = found(&[("a.test.js", &before, &after)]);
        let found: Vec<_> = signals.iter().map(|signal| &*signal.detail).collect();
        assert_eq!(found, details, "{after}");
    }
}
