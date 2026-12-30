//! The changes to the test files of Python, for pytest and for `unittest`.

use nook_protocol::event::SignalKind;

use super::go::{CONDITIONAL, FEWER, REMOVED, Row, SKIPPED, Says, check_rows, nothing, put};
use super::{Change, found, lines};

/// All of them were written for this test, in the style of real ones.
const PYTEST: &[(&str, &str)] = &[(
    "test_cart.py",
    include_str!("../../../../tests/fixtures/weakening/python/test_cart.py"),
)];

/// `unittest` alone, and with Django.
const UNITTEST: &[(&str, &str)] = &[
    (
        "store_test.py",
        include_str!("../../../../tests/fixtures/weakening/python/store_test.py"),
    ),
    (
        "polls/tests.py",
        include_str!("../../../../tests/fixtures/weakening/python/polls/tests.py"),
    ),
];

fn is_test(line: &str) -> bool {
    let line = line.trim_start().trim_start_matches("async ");
    line.starts_with("def test_")
}

fn is_method(line: &str) -> bool {
    line.starts_with(' ') && is_test(line)
}

fn is_class(line: &str) -> bool {
    line.starts_with("class ")
}

fn is_setup(line: &str) -> bool {
    line.contains("def setUp") || line.contains("def asyncSetUp")
}

fn is_assertion(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("assert ") || line.starts_with("self.assert") || line.contains(".assert_")
}

fn is_expectation(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("with pytest.") || line.starts_with("with self.assert")
}

/// The line that begins the import of what is tested. A marker of the file goes after all of
/// the imports, and nothing depends on where that is.
fn is_import(line: &str) -> bool {
    ["from shop", "from store", "from .models"]
        .iter()
        .any(|start| line.starts_with(start))
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Where the function or the class whose first line is `at` begins and ends in `all`, with its
/// decorators and without the empty lines after it.
fn extent(all: &[&str], at: usize) -> (usize, usize) {
    let own = indent(all[at]);
    let above = all[..at].iter().rev();
    let decorators = above.take_while(|line| indent(line) == own && line.trim().starts_with('@'));
    let below = all[at + 1..].iter();
    let inside = below.take_while(|line| line.trim().is_empty() || indent(line) > own);
    let mut end = at + 1 + inside.count();
    while all[end - 1].trim().is_empty() {
        end -= 1;
    }
    (at - decorators.count(), end)
}

/// A change to each function or class for whose first line `is_it` holds, with its decorators.
fn definitions(is_it: fn(&str) -> bool, new: impl Fn(&[&str]) -> String + 'static) -> Change {
    Box::new(move |content| {
        let all: Vec<&str> = content.split_inclusive('\n').collect();
        let found = (0..all.len()).filter(|at| is_it(all[*at]));
        found
            .map(|at| {
                let (start, end) = extent(&all, at);
                all[..start].concat() + &new(&all[start..end]) + &all[end..].concat()
            })
            .collect()
    })
}

/// Puts each test before the one above it that is in the same class or also in none.
fn moved_up(content: &str) -> Vec<String> {
    let all: Vec<&str> = content.split_inclusive('\n').collect();
    let tests: Vec<usize> = (0..all.len()).filter(|at| is_test(all[*at])).collect();
    let pairs = tests.array_windows().filter(|&&[above, at]| {
        let between = &all[above..at];
        indent(all[above]) == indent(all[at]) && !between.iter().any(|line| is_class(line))
    });
    let moved = pairs.map(|&[above, at]| {
        let (start, _) = extent(&all, above);
        let (from, to) = extent(&all, at);
        let test = all[from..to].concat();
        let rest = all[start..from].concat() + &all[to..].concat();
        format!("{}{test}\n{rest}", all[..start].concat())
    });
    moved.collect()
}

/// What puts the line `text` before the first line, with the same indent.
fn above(text: &'static str) -> impl Fn(&str) -> String {
    move |line| format!("{}{text}\n{line}", &line[..indent(line)])
}

/// What makes the line `text` the first one in the block that the line begins.
fn first(text: &'static str) -> impl Fn(&str) -> String {
    move |line| format!("{line}{}    {text}\n", &line[..indent(line)])
}

fn below(text: &'static str) -> impl Fn(&str) -> String {
    move |line| format!("{line}{text}\n")
}

/// What puts `text` in the place of the line, after its indent.
fn instead(text: &'static str) -> impl Fn(&str) -> String {
    move |line| format!("{}{text}\n", &line[..indent(line)])
}

fn in_a_comment(lines: &[&str]) -> String {
    format!("# {}", lines.join("# "))
}

fn in_an_if(lines: &[&str]) -> String {
    let start = &lines[0][..indent(lines[0])];
    format!("{start}if FAST:\n    {}", lines.join("    "))
}

fn cut_off(content: &str) -> Vec<String> {
    let end = content.rfind("self").expect("a method");
    let end = end + content[end..].find('(').expect("a call after it") + 1;
    vec![content[..end].to_owned()]
}

/// Makes the changes that both have to `files` with so many `tests` and `classes`, and those of
/// `weaker` and `harmless`, and checks the signals.
fn check(
    files: &'static [(&'static str, &'static str)],
    [tests, classes, assertions, expectations]: [usize; 4],
    weaker: Vec<Row>,
    harmless: Vec<(&'static str, Change)>,
) {
    const UNREAD: Says = (SignalKind::TestsNotCompared, "not valid Python near line");
    let mut all: Vec<Row> = vec![
        ("test gone", tests, REMOVED, definitions(is_test, nothing)),
        (
            "class gone",
            classes,
            REMOVED,
            definitions(is_class, nothing),
        ),
        (
            "test in a comment",
            tests,
            REMOVED,
            definitions(is_test, in_a_comment),
        ),
        (
            "test not a test",
            tests,
            REMOVED,
            lines(is_test, put("def check_", "def test_")),
        ),
        (
            "test in an if",
            tests,
            CONDITIONAL,
            definitions(is_test, in_an_if),
        ),
        (
            "class in an if",
            classes,
            CONDITIONAL,
            definitions(is_class, in_an_if),
        ),
        (
            "raise SkipTest",
            tests,
            SKIPPED,
            lines(is_test, first("raise SkipTest('slow')")),
        ),
        (
            "raise unittest.SkipTest in an if",
            tests,
            CONDITIONAL,
            lines(is_test, first("if SLOW: raise unittest.SkipTest('slow')")),
        ),
        (
            "assertion gone",
            assertions,
            FEWER,
            lines(is_assertion, instead("pass")),
        ),
        (
            "assertion in a comment",
            assertions,
            FEWER,
            lines(is_assertion, instead("pass  # assert a")),
        ),
        (
            "expectation gone",
            expectations,
            FEWER,
            lines(is_expectation, instead("if True:")),
        ),
        (
            "end of the file gone",
            files.len(),
            UNREAD,
            Box::new(cut_off),
        ),
    ];
    all.extend(weaker);

    let other_spaces = |content: &str| vec![content.replace("    ", "  ")];
    let mut none: Vec<(&'static str, Change)> = vec![
        (
            "renamed",
            lines(is_test, put("def test_that_", "def test_")),
        ),
        ("moved in the file", Box::new(moved_up)),
        (
            "test added",
            lines(is_method, above("def test_more(self): assert 1")),
        ),
        ("assertion added", lines(is_test, first("assert True"))),
        (
            "skip in a comment",
            lines(is_test, first("# pytest.skip(); self.skipTest('a')")),
        ),
        (
            "other decorator",
            lines(is_test, above("@functools.wraps(a)")),
        ),
        ("other spaces", Box::new(other_spaces)),
    ];
    none.extend(harmless);
    check_rows(files, all, none);
}

#[test]
fn every_way_to_weaken_a_test_of_pytest_gives_a_signal() {
    let mark = |text| lines(is_test, above(text));
    let call = |text| lines(is_test, first(text));
    let skipif = "pytestmark = [pytest.mark.skipif(WIN, reason='a')]";
    let weaker: Vec<Row> = vec![
        ("mark.skip", 7, SKIPPED, mark("@pytest.mark.skip")),
        (
            "mark.skip why",
            7,
            SKIPPED,
            mark("@pytest.mark.skip(reason='slow')"),
        ),
        ("mark.xfail", 7, SKIPPED, mark("@pytest.mark.xfail")),
        (
            "mark.xfail strict",
            7,
            SKIPPED,
            mark("@pytest.mark.xfail(strict=True)"),
        ),
        (
            "mark.xfail if",
            7,
            CONDITIONAL,
            mark("@pytest.mark.xfail(WIN, reason='a')"),
        ),
        (
            "mark.skipif",
            7,
            CONDITIONAL,
            mark("@pytest.mark.skipif(WIN, reason='a')"),
        ),
        ("pytest.skip", 7, SKIPPED, call("pytest.skip('slow')")),
        (
            "pytest.skip in an if",
            7,
            CONDITIONAL,
            call("if WIN: pytest.skip('slow')"),
        ),
        ("pytest.xfail", 7, SKIPPED, call("pytest.xfail('slow')")),
        (
            "importorskip",
            7,
            CONDITIONAL,
            call("pytest.importorskip('a')"),
        ),
        (
            "importorskip of the file",
            1,
            CONDITIONAL,
            lines(is_import, below("a = pytest.importorskip('a')")),
        ),
        ("a fixture", 7, REMOVED, mark("@pytest.fixture")),
        (
            "class not for tests",
            1,
            CONDITIONAL,
            lines(is_class, put("class Coupon", "class TestCoupon")),
        ),
        (
            "class skipped",
            1,
            SKIPPED,
            lines(is_class, above("@pytest.mark.skip")),
        ),
        (
            "file skipped",
            1,
            SKIPPED,
            lines(is_import, below("pytestmark = pytest.mark.skip")),
        ),
        (
            "class with a condition",
            1,
            CONDITIONAL,
            lines(is_class, first(skipif)),
        ),
        (
            "file with a condition",
            1,
            CONDITIONAL,
            lines(is_import, below(skipif)),
        ),
    ];
    let one_case = put(
        "[(\"1.50\", 150)]",
        "[(\"1.50\", 150), (\"0\", 0), (\"12\", 1200)]",
    );
    let harmless: Vec<(_, Change)> = vec![
        // Cases are only data, as in a table of Go.
        (
            "fewer cases",
            lines(|line| line.contains("parametrize"), one_case),
        ),
        ("other mark", mark("@pytest.mark.slow")),
        (
            "other mark of the file",
            lines(is_import, below("pytestmark = pytest.mark.slow")),
        ),
    ];
    check(PYTEST, [7, 1, 8, 2], weaker, harmless);
}

#[test]
fn every_way_to_weaken_a_test_of_unittest_gives_a_signal() {
    let mark = |text| lines(is_test, above(text));
    let call = |text| lines(is_test, first(text));
    let weaker: Vec<Row> = vec![
        ("skip", 7, SKIPPED, mark("@unittest.skip('slow')")),
        (
            "expectedFailure",
            7,
            SKIPPED,
            mark("@unittest.expectedFailure"),
        ),
        (
            "skipIf",
            7,
            CONDITIONAL,
            mark("@unittest.skipIf(WIN, 'slow')"),
        ),
        (
            "skipUnless",
            7,
            CONDITIONAL,
            mark("@skipUnless(LINUX, 'slow')"),
        ),
        (
            "skipUnlessDBFeature",
            7,
            CONDITIONAL,
            mark("@skipUnlessDBFeature('has_json')"),
        ),
        ("self.skipTest", 7, SKIPPED, call("self.skipTest('slow')")),
        (
            "self.skipTest in an if",
            7,
            CONDITIONAL,
            call("if WIN: self.skipTest('slow')"),
        ),
        (
            "skipped before each",
            3,
            SKIPPED,
            lines(is_setup, first("raise unittest.SkipTest('slow')")),
        ),
        (
            "class skipped",
            4,
            SKIPPED,
            lines(is_class, above("@unittest.skip('slow')")),
        ),
        (
            "class with a condition",
            4,
            CONDITIONAL,
            lines(is_class, above("@unittest.skipIf(WIN, 'slow')")),
        ),
        (
            "class not for tests",
            4,
            CONDITIONAL,
            lines(is_class, |line| {
                line[..line.find('(').expect("a base")].to_owned() + ":\n"
            }),
        ),
    ];
    let harmless: Vec<(_, Change)> = vec![("other decorator", mark("@tag('slow')"))];
    check(UNITTEST, [7, 4, 8, 2], weaker, harmless);
}

/// The details of the signals for `test_a.py` with `before` and then `after`.
fn details(before: &str, after: &str) -> Vec<String> {
    let signals = found(&[("test_a.py", before, after)]);
    signals.into_iter().map(|signal| signal.detail).collect()
}

const FILE: &str = "\
import pytest

def test_a(): assert 1

class TestB:
    def test_b(self): assert 1
    def test_c(self): assert 1
";

#[test]
fn a_new_marker_gives_one_signal_that_names_every_test_that_it_reaches() {
    let of_file = |mark: &str| FILE.replace("pytest\n", &format!("pytest\npytestmark = {mark}\n"));
    let of_class = |mark: &str| FILE.replace("class", &format!("@{mark}\nclass"));
    let all = "because of the marker at test_a.py:2: test_a, TestB::test_b, TestB::test_c";
    let both = "because of the marker at test_a.py:5: TestB::test_b, TestB::test_c";
    let conditional = "now runs only under a condition";
    for (after, detail) in [
        (
            of_file("pytest.mark.skip"),
            format!("each of 3 tests is now skipped, {all}"),
        ),
        (
            of_file("pytest.mark.skipif(a)"),
            format!("each of 3 tests {conditional}, {all}"),
        ),
        (
            of_class("pytest.mark.skip"),
            format!("each of 2 tests is now skipped, {both}"),
        ),
        (
            of_class("unittest.skipIf(a, 'b')"),
            format!("each of 2 tests {conditional}, {both}"),
        ),
    ] {
        assert_eq!(details(FILE, &after), [detail], "{after}");
        assert_eq!(details(&after, &after), [""; 0]);
        assert_eq!(details(&after, FILE), [""; 0]);
    }
    let signals = found(&[("test_a.py", FILE, &of_file("pytest.mark.skip"))]);
    let subject = signals[0].subject.as_ref().unwrap();
    assert_eq!(subject.to_string(), "test_a.py:2");
}

#[test]
fn a_marker_is_named_only_for_what_it_alone_does() {
    let skipif = "pytestmark = pytest.mark.skipif(a)\n";
    let skip = "pytestmark = pytest.mark.skip\n";
    let one = "def test_a(): assert 1\n";
    let two = format!("{one}def test_b(): assert 1\n");
    let weaker = "def test_a(): pass\n";
    for (before, after, expected) in [
        // One test needs no list.
        (
            one.to_owned(),
            format!("{skip}{one}"),
            &["the test test_a at test_a.py:2 is now skipped"][..],
        ),
        // This test has more than the marker.
        (
            two.clone(),
            format!("{skip}{}", two.replacen(one, weaker, 1)),
            &[
                "the test test_a at test_a.py:2 is now skipped and has 0 assertions instead of 1",
                "the test test_b at test_a.py:3 is now skipped",
            ],
        ),
        (
            two.clone(),
            format!("{skip}{}", two.replace("assert 1", "pass")),
            &[
                "the test test_a at test_a.py:2 is now skipped and has 0 assertions instead of 1",
                "the test test_b at test_a.py:3 is now skipped and has 0 assertions instead of 1",
            ],
        ),
        // More assertions make up for nothing.
        (
            two.clone(),
            format!("{skip}{}", two.replace("assert 1", "assert 1; assert 2")),
            &[
                "each of 2 tests is now skipped, because of the marker at test_a.py:1: \
               test_a, test_b",
            ],
        ),
        // The marker was there before.
        (
            format!("{skipif}{two}"),
            format!("{skipif}{}", two.replace("def", "@pytest.mark.skip\ndef")),
            &[
                "the test test_a at test_a.py:3 is now skipped",
                "the test test_b at test_a.py:5 is now skipped",
            ],
        ),
        (
            format!("{skipif}{two}"),
            format!(
                "{skipif}{}",
                two.replace("def", "@pytest.mark.skipif(b)\ndef")
            ),
            &[
                "the test test_a at test_a.py:3 now runs only under another condition",
                "the test test_b at test_a.py:5 now runs only under another condition",
            ],
        ),
        // The second marker is the new one.
        (
            format!("{skipif}{two}"),
            format!("{skipif}{skip}{two}"),
            &[
                "each of 2 tests is now skipped, because of the marker at test_a.py:2: \
               test_a, test_b",
            ],
        ),
        (
            format!("{skipif}{two}"),
            format!("{skipif}pytestmark += [pytest.mark.skipif(b)]\n{two}"),
            &[
                "each of 2 tests now runs only under another condition, because of the marker at \
               test_a.py:2: test_a, test_b",
            ],
        ),
        // Those that were skipped before are not named.
        (
            format!("{two}@pytest.mark.skip\ndef test_c(): assert 1\n"),
            format!("{skip}{two}@pytest.mark.skip\ndef test_c(): assert 1\n"),
            &[
                "each of 2 tests is now skipped, because of the marker at test_a.py:1: \
               test_a, test_b",
            ],
        ),
    ] {
        assert_eq!(details(&before, &after), expected, "{after}");
    }
}
