//! The changes to the test files of Go that use Ginkgo and Gomega.

use nook_protocol::event::SignalKind;

use super::go::{CONDITIONAL, FEWER, REMOVED, Row, SKIPPED, check_rows, ends, first, nothing, put};
use super::{Change, blocks, lines};

/// Written for this test, in the style of real ones: one imports the names of Ginkgo and
/// Gomega, and the other one uses them with their packages.
const FILES: &[(&str, &str)] = &[
    (
        "cart/cart_test.go",
        include_str!("../../../../tests/fixtures/weakening/go/cart/cart_test.go"),
    ),
    (
        "cart/order_test.go",
        include_str!("../../../../tests/fixtures/weakening/go/cart/order_test.go"),
    ),
];

/// The line from the name of the function of Ginkgo that it calls, if it calls one.
fn call(line: &str) -> &str {
    let line = line.trim_start().trim_start_matches("var _ = ");
    line.trim_start_matches("ginkgo.")
}

fn is_it(line: &str) -> bool {
    call(line).starts_with("It(")
}

fn is_group(line: &str) -> bool {
    let starts = ["Describe(", "Context(", "When("];
    starts.iter().any(|start| call(line).starts_with(start))
}

fn is_table(line: &str) -> bool {
    call(line).starts_with("DescribeTable(")
}

fn is_entry(line: &str) -> bool {
    call(line).starts_with("Entry(")
}

fn is_any(line: &str) -> bool {
    is_it(line) || is_group(line) || is_table(line) || is_entry(line)
}

fn is_it_or_group(line: &str) -> bool {
    is_it(line) || is_group(line)
}

fn is_before_each(line: &str) -> bool {
    call(line).starts_with("BeforeEach(")
}

fn is_condition(line: &str) -> bool {
    line.contains("if !hasNetwork()")
}

fn is_run(line: &str) -> bool {
    call(line).starts_with("RunSpecs(")
}

fn is_comparison(line: &str) -> bool {
    let line = line.trim_start();
    let starts = ["Expect(", "Ω(", "gomega."];
    starts.iter().any(|start| line.starts_with(start))
}

fn is_assertion(line: &str) -> bool {
    is_comparison(line) || call(line).starts_with("Fail(")
}

/// What puts `letter` before the name of the function.
fn mark(letter: char) -> impl Fn(&str) -> String {
    move |line| {
        let call = call(line);
        format!(
            "{}{letter}{call}",
            line.strip_suffix(call).expect("the end")
        )
    }
}

/// Takes away what a value is compared with.
fn without_matcher(line: &str) -> String {
    let mut methods = [").To(", ").NotTo(", ").Should("].iter();
    let at = methods.find_map(|method| line.find(method));
    format!("{})\n", &line[..at.expect("a comparison")])
}

const FOCUSED: (SignalKind, &str) = (SignalKind::TestFocused, "is focused");

fn weaker() -> Vec<Row> {
    let commented = |lines: &[&str]| format!("/*{}*/\n", lines.concat());
    let pending = lines(is_it_or_group, put("Pending, func() {", "func() {"));
    let focus = lines(is_it_or_group, put("ginkgo.Focus, func() {", "func() {"));
    let skip = lines(is_it, first("Skip(\"flaky\")"));
    let skip_each = lines(is_before_each, first("ginkgo.Skip(\"flaky\")"));
    let skip_short = lines(is_it, first("if isShort() { Skip(\"slow\") }"));
    let always = lines(is_condition, put("{", "if !hasNetwork() {"));
    let no_assertion = lines(is_assertion, |_| String::new());
    let commented_assertion = lines(is_assertion, |line| format!("//{line}"));
    vec![
        ("It gone", 6, REMOVED, blocks(is_it, ends, nothing)),
        (
            "It in a comment",
            6,
            REMOVED,
            blocks(is_it, ends, commented),
        ),
        ("group gone", 4, REMOVED, blocks(is_group, ends, nothing)),
        ("Entry gone", 2, REMOVED, lines(is_entry, |_| String::new())),
        ("P", 13, SKIPPED, lines(is_any, mark('P'))),
        ("X", 13, SKIPPED, lines(is_any, mark('X'))),
        ("Pending", 10, SKIPPED, pending),
        ("Skip", 6, SKIPPED, skip),
        ("Skip before each", 2, SKIPPED, skip_each),
        ("always skipped", 1, SKIPPED, always),
        ("Skip under a condition", 6, CONDITIONAL, skip_short),
        ("assertion gone", 12, FEWER, no_assertion),
        ("assertion in a comment", 12, FEWER, commented_assertion),
        (
            "matcher gone",
            11,
            FEWER,
            lines(is_comparison, without_matcher),
        ),
        ("RunSpecs gone", 1, FEWER, lines(is_run, |_| String::new())),
        ("F", 13, FOCUSED, lines(is_any, mark('F'))),
        ("Focus", 10, FOCUSED, focus),
    ]
}

/// Moves each `It` to the beginning of the first group.
fn reordered(content: &str) -> Vec<String> {
    let marked = blocks(is_it, ends, |lines| format!("\0{}\0", lines.concat()));
    let move_it = |content: &String| {
        let [above, block, below] = content.split('\0').collect::<Vec<_>>()[..] else {
            panic!("the block is marked twice: {content:?}");
        };
        let group = above.find("Describe(").expect("a group");
        let start = group + above[group..].find('\n').expect("a line") + 1;
        let (before, after) = above.split_at(start);
        format!("{before}{block}{after}{below}")
    };
    marked(content).iter().map(move_it).collect()
}

fn harmless() -> Vec<(&'static str, Change)> {
    let more = |new: &'static str| move |line: &str| format!("{new}\n{line}");
    let it = more("It(\"does more\", func() { Expect(1).To(Equal(1)) })");
    let entry = more("Entry(\"is more\", 1, 1),");
    let label = put("Label(\"slow\"), func() {", "func() {");
    vec![
        ("renamed", lines(is_any, put("(\"now ", "(\""))),
        ("It moved", Box::new(reordered)),
        ("It added", lines(is_it, it)),
        ("Entry added", lines(is_entry, entry)),
        ("another name of It", lines(is_it, put("Specify(", "It("))),
        (
            "assertion added",
            lines(is_it, first("Expect(1).To(Equal(1))")),
        ),
        ("label added", lines(is_it_or_group, label)),
        ("Skip in a comment", lines(is_it, first("// Skip()"))),
        ("Skip gone", blocks(is_condition, ends, nothing)),
    ]
}

#[test]
fn every_way_to_weaken_or_focus_a_test_of_ginkgo_gives_a_signal() {
    check_rows(FILES, weaker(), harmless());
}
