//! The changes to the test files of Go.

use super::{Change, Project, Weakening, blocks, check, lines, to_the_end};
use crate::event::SignalKind;

/// Written for this test, in the style of real ones: the package `testing`, and testify.
const FILES: &[(&str, &str)] = &[
    (
        "span_test.go",
        include_str!("../../../tests/fixtures/weakening/go/span_test.go"),
    ),
    (
        "store/store_test.go",
        include_str!("../../../tests/fixtures/weakening/go/store/store_test.go"),
    ),
];

fn is_test(line: &str) -> bool {
    line.starts_with("func Test")
}

fn is_fuzz(line: &str) -> bool {
    line.starts_with("func Fuzz")
}

fn is_function(line: &str) -> bool {
    is_test(line) || is_fuzz(line) || line.starts_with("func Example")
}

fn is_subtest(line: &str) -> bool {
    line.trim_start().starts_with("t.Run(")
}

fn is_short(line: &str) -> bool {
    line.contains("if testing.Short()")
}

fn is_output(line: &str) -> bool {
    line.contains("utput:")
}

fn is_assertion(line: &str) -> bool {
    let line = line.trim_start();
    let starts = ["t.Error", "t.Fatal", "assert.", "require."];
    starts.iter().any(|start| line.starts_with(start))
}

/// The next line that closes a brace and is indented like the first one.
fn ends(first: &str, line: &str) -> bool {
    let indent = |line: &str| line.len() - line.trim_start().len();
    indent(line) == indent(first) && line.trim_start().starts_with('}')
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
const UNREAD: (SignalKind, &str) = (SignalKind::TestsNotCompared, "not valid Go near line");

/// What is changed, in how many places, the signal, and how it is changed.
fn weaker() -> Vec<(&'static str, usize, (SignalKind, &'static str), Change)> {
    let short = first("if testing.Short() { t.Skip(\"slow\") }");
    let commented = |lines: &[&str]| format!("/*{}*/\n", lines.concat());
    let constrained = |content: &str| vec![format!("//go:build integration\n\n{content}")];
    let cut_off = |content: &str| {
        let end = content.trim_end().rfind('\n').expect("several lines");
        vec![content[..end].to_owned()]
    };
    let gone = blocks(is_function, ends, nothing);
    let in_a_comment = blocks(is_function, ends, commented);
    let no_test = lines(is_test, put("test", "Test"));
    let skip = lines(is_test, first("t.Skip(\"flaky\")"));
    let skip_now = lines(is_test, first("t.SkipNow()"));
    let skipf = lines(is_test, first("t.Skipf(\"%d\", 1)"));
    let skip_fuzz = lines(is_fuzz, first("f.Skip()"));
    let always = lines(is_short, put("{", "if testing.Short() {"));
    let skip_subtest = lines(is_subtest, first("t.Skip()"));
    let no_assertion = lines(is_assertion, |_| String::new());
    let commented_assertion = lines(is_assertion, |line| format!("//{line}"));
    vec![
        ("function gone", 11, REMOVED, gone),
        ("function in a comment", 11, REMOVED, in_a_comment),
        ("function not a test", 8, REMOVED, no_test),
        (
            "output gone",
            2,
            REMOVED,
            lines(is_output, |_| String::new()),
        ),
        ("t.Skip", 8, SKIPPED, skip),
        ("t.SkipNow", 8, SKIPPED, skip_now),
        ("t.Skipf", 8, SKIPPED, skipf),
        ("f.Skip", 1, SKIPPED, skip_fuzz),
        ("always skipped", 1, SKIPPED, always),
        ("testing.Short", 8, CONDITIONAL, lines(is_test, short)),
        ("subtest skipped", 4, CONDITIONAL, skip_subtest),
        ("build constraint", 2, CONDITIONAL, Box::new(constrained)),
        ("assertion gone", 22, FEWER, no_assertion),
        ("assertion in a comment", 22, FEWER, commented_assertion),
        ("end of the file gone", 2, UNREAD, Box::new(cut_off)),
    ]
}

fn harmless() -> Vec<(&'static str, Change)> {
    let more = "\nfunc TestMore(t *testing.T) { t.Error(1) }\n";
    let added = move |content: &str| vec![format!("{content}{more}")];
    let other_spaces = |content: &str| vec![content.replace('\t', "  ")];
    let constraint = |line: &str| format!("//go:build a\n\n{line}");
    vec![
        ("function renamed", lines(is_test, put("TestThat", "Test"))),
        ("function moved in the file", to_the_end(is_function, ends)),
        ("function added", Box::new(added)),
        ("assertion added", lines(is_test, first("t.Error(1)"))),
        ("skip in a comment", lines(is_test, first("// t.Skip()"))),
        ("skip gone", blocks(is_short, ends, nothing)),
        ("other spaces", Box::new(other_spaces)),
        ("constraint after the package", lines(is_test, constraint)),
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
