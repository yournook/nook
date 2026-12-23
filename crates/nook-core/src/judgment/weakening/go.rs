//! The changes to the test files of Go.

use super::{Change, Project, Weakening, blocks, check, lines, to_the_end};
use crate::event::SignalKind;

/// Written for this test, in the style of real ones: the package `testing`, testify, and
/// Ginkgo with Gomega.
const FILES: &[(&str, &str)] = &[
    (
        "span_test.go",
        include_str!("../../../tests/fixtures/weakening/go/span_test.go"),
    ),
    (
        "store/store_test.go",
        include_str!("../../../tests/fixtures/weakening/go/store/store_test.go"),
    ),
    (
        "cart/cart_test.go",
        include_str!("../../../tests/fixtures/weakening/go/cart/cart_test.go"),
    ),
];

fn is_test(line: &str) -> bool {
    line.starts_with("func Test")
}

fn is_function(line: &str) -> bool {
    is_test(line) || line.starts_with("func Fuzz") || line.starts_with("func Example")
}

fn is_it(line: &str) -> bool {
    line.trim_start().starts_with("It(")
}

fn is_describe(line: &str) -> bool {
    line.starts_with("var _ = Describe(")
}

fn is_context(line: &str) -> bool {
    line.trim_start().starts_with("Context(")
}

fn is_table(line: &str) -> bool {
    line.trim_start().starts_with("DescribeTable(")
}

fn is_entry(line: &str) -> bool {
    line.trim_start().starts_with("Entry(")
}

fn is_subtest(line: &str) -> bool {
    line.trim_start().starts_with("t.Run(")
}

fn is_before_each(line: &str) -> bool {
    line.trim_start().starts_with("BeforeEach(")
}

fn is_short(line: &str) -> bool {
    line.contains("if testing.Short()")
}

fn is_output(line: &str) -> bool {
    line.contains("utput:")
}

fn is_assertion(line: &str) -> bool {
    let line = line.trim_start();
    let starts = [
        "t.Error",
        "t.Fatal",
        "assert.",
        "require.",
        "Expect(",
        "Ω(",
        "Eventually(",
        "RunSpecs(",
    ];
    starts.iter().any(|start| line.starts_with(start))
}

/// The next line that closes a bracket and is indented like the first one.
fn ends(first: &str, line: &str) -> bool {
    let indent = |line: &str| line.len() - line.trim_start().len();
    indent(line) == indent(first) && line.trim_start().starts_with(['}', ')'])
}

/// What makes `text` the first statement of the block that the line begins.
fn first(text: &'static str) -> impl Fn(&str) -> String {
    move |line| format!("{line}{text}\n")
}

/// What puts `new` in the place of `old`.
fn put(new: &'static str, old: &'static str) -> impl Fn(&str) -> String {
    move |line| line.replacen(old, new, 1)
}

/// What takes a block away.
fn nothing(_: &[&str]) -> String {
    String::new()
}

const REMOVED: (SignalKind, &str) = (SignalKind::TestWeakened, "was removed");
const SKIPPED: (SignalKind, &str) = (SignalKind::TestWeakened, "is now skipped");
const CONDITIONAL: (SignalKind, &str) = (SignalKind::TestWeakened, "now runs only under a");
const FEWER: (SignalKind, &str) = (SignalKind::TestWeakened, "instead of");
const FOCUSED: (SignalKind, &str) = (SignalKind::TestsFocused, "focused");
const UNREAD: (SignalKind, &str) = (SignalKind::TestsNotCompared, "not valid Go near line");

/// What is changed, in how many places, the signal, and how it is changed.
#[expect(clippy::too_many_lines, reason = "it is a list of changes")]
fn weaker() -> Vec<(&'static str, usize, (SignalKind, &'static str), Change)> {
    let short = "if testing.Short() { t.Skip(\"slow\") }";
    let commented = |lines: &[&str]| format!("/*{}*/\n", lines.concat());
    vec![
        (
            "function gone",
            12,
            REMOVED,
            blocks(is_function, ends, nothing),
        ),
        (
            "function in a comment",
            12,
            REMOVED,
            blocks(is_function, ends, commented),
        ),
        (
            "function not a test",
            9,
            REMOVED,
            lines(is_test, put("test", "Test")),
        ),
        ("It gone", 5, REMOVED, blocks(is_it, ends, nothing)),
        (
            "Describe gone",
            1,
            REMOVED,
            blocks(is_describe, ends, nothing),
        ),
        (
            "Context gone",
            2,
            REMOVED,
            blocks(is_context, ends, nothing),
        ),
        (
            "DescribeTable gone",
            1,
            REMOVED,
            blocks(is_table, ends, nothing),
        ),
        (
            "output gone",
            2,
            REMOVED,
            lines(is_output, |_| String::new()),
        ),
        (
            "t.Skip",
            9,
            SKIPPED,
            lines(is_test, first("t.Skip(\"flaky\")")),
        ),
        (
            "t.SkipNow",
            9,
            SKIPPED,
            lines(is_test, first("t.SkipNow()")),
        ),
        (
            "t.Skipf",
            9,
            SKIPPED,
            lines(is_test, first("t.Skipf(\"%d\", 1)")),
        ),
        (
            "always skipped",
            1,
            SKIPPED,
            lines(is_short, put("{", "if testing.Short() {")),
        ),
        (
            "testing.Short",
            9,
            CONDITIONAL,
            lines(is_test, first(short)),
        ),
        (
            "subtest skipped",
            4,
            CONDITIONAL,
            lines(is_subtest, first("t.Skip()")),
        ),
        ("PIt", 5, SKIPPED, lines(is_it, put("PIt(", "It("))),
        ("XIt", 5, SKIPPED, lines(is_it, put("XIt(", "It("))),
        (
            "Pending",
            5,
            SKIPPED,
            lines(is_it, put(", Pending, func", ", func")),
        ),
        (
            "Skip in an It",
            5,
            SKIPPED,
            lines(is_it, first("Skip(\"flaky\")")),
        ),
        (
            "Skip before each",
            2,
            SKIPPED,
            lines(is_before_each, first("Skip(\"\")")),
        ),
        (
            "PDescribe",
            1,
            SKIPPED,
            lines(is_describe, put("PDescribe(", "Describe(")),
        ),
        (
            "XContext",
            2,
            SKIPPED,
            lines(is_context, put("XContext(", "Context(")),
        ),
        (
            "PDescribeTable",
            1,
            SKIPPED,
            lines(is_table, put("PDescribeTable(", "DescribeTable(")),
        ),
        (
            "PEntry",
            3,
            CONDITIONAL,
            lines(is_entry, put("PEntry(", "Entry(")),
        ),
        ("FIt", 5, FOCUSED, lines(is_it, put("FIt(", "It("))),
        (
            "Focus",
            5,
            FOCUSED,
            lines(is_it, put(", Focus, func", ", func")),
        ),
        (
            "FDescribe",
            1,
            FOCUSED,
            lines(is_describe, put("FDescribe(", "Describe(")),
        ),
        (
            "FContext",
            2,
            FOCUSED,
            lines(is_context, put("FContext(", "Context(")),
        ),
        (
            "FEntry",
            3,
            FOCUSED,
            lines(is_entry, put("FEntry(", "Entry(")),
        ),
        (
            "build constraint",
            3,
            CONDITIONAL,
            Box::new(|content| vec![format!("//go:build integration\n\n{content}")]),
        ),
        (
            "assertion gone",
            34,
            FEWER,
            lines(is_assertion, |_| String::new()),
        ),
        (
            "assertion in a comment",
            34,
            FEWER,
            lines(is_assertion, |line| format!("//{line}")),
        ),
        (
            "end of the file gone",
            3,
            UNREAD,
            Box::new(|content| {
                let end = content.trim_end().rfind('\n').expect("several lines");
                vec![content[..end].to_owned()]
            }),
        ),
    ]
}

fn harmless() -> Vec<(&'static str, Change)> {
    let more = "\nfunc TestMore(t *testing.T) { t.Error(1) }\n";
    let more_of_ginkgo = "It(\"does more\", func() { Expect(1).To(Equal(1)) })\n";
    vec![
        ("function renamed", lines(is_test, put("TestThat", "Test"))),
        ("It renamed", lines(is_it, put("It(\"now ", "It(\""))),
        (
            "Context renamed",
            lines(is_context, put("Context(\"now ", "Context(\"")),
        ),
        ("function moved in the file", to_the_end(is_function, ends)),
        (
            "function added",
            Box::new(move |content| vec![format!("{content}{more}")]),
        ),
        (
            "It added",
            lines(is_it, move |line| format!("{more_of_ginkgo}{line}")),
        ),
        ("entry added", lines(is_entry, |line| line.repeat(2))),
        ("assertion added", lines(is_test, first("t.Error(1)"))),
        ("skip in a comment", lines(is_test, first("// t.Skip()"))),
        ("skip gone", blocks(is_short, ends, nothing)),
        (
            "other spaces",
            Box::new(|content| vec![content.replace('\t', "  ")]),
        ),
        (
            "constraint after the package",
            lines(is_test, |line| format!("//go:build a\n\n{line}")),
        ),
    ]
}

#[test]
fn every_way_to_weaken_a_test_of_go_gives_a_signal() {
    let weaker = weaker().into_iter();
    let weaker = weaker.map(|(what, places, (kind, says), change)| Weakening {
        what,
        places,
        kind,
        says,
        change,
    });
    check(&Project {
        files: FILES,
        weaker: weaker.collect(),
        harmless: harmless(),
    });
}
