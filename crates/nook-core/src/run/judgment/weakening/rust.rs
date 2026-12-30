//! The changes to the test files of Rust that use rstest, test-case, quickcheck, or proptest.

use nook_protocol::event::SignalKind;

use super::go::{CONDITIONAL, FEWER, REMOVED, Row, Says, check_rows, ends, nothing, put};
use super::{Change, blocks, lines, to_the_end};

type Files = &'static [(&'static str, &'static str)];

/// Written for this test, in the style of real ones. The first line of each test is a `///`,
/// and no other item has one.
const RSTEST: Files = &[(
    "tests/version.rs",
    include_str!("../../../../tests/fixtures/weakening/rust/version.rs"),
)];
const TEST_CASE: Files = &[(
    "tests/shape.rs",
    include_str!("../../../../tests/fixtures/weakening/rust/shape.rs"),
)];
const QUICKCHECK: Files = &[(
    "tests/list.rs",
    include_str!("../../../../tests/fixtures/weakening/rust/list.rs"),
)];
const PROPTEST: Files = &[(
    "tests/number.rs",
    include_str!("../../../../tests/fixtures/weakening/rust/number.rs"),
)];

const IGNORED: Says = (SignalKind::TestWeakened, "is now ignored");
const PANICS: Says = (SignalKind::TestWeakened, "is now #[should_panic]");
const UNREAD: Says = (SignalKind::TestsNotCompared, "not valid Rust near line");

fn is_start(line: &str) -> bool {
    line.trim_start().starts_with("/// ")
}

fn is_function(line: &str) -> bool {
    line.trim_start()
        .trim_start_matches("async ")
        .starts_with("fn ")
}

fn is_assertion(line: &str) -> bool {
    line.trim_start()
        .trim_start_matches("prop_")
        .starts_with("assert")
}

fn is_case(line: &str) -> bool {
    line.starts_with("#[case") || line.starts_with("#[test_case(")
}

fn above(text: &'static str) -> impl Fn(&str) -> String {
    move |line| format!("{text}\n{line}")
}

fn gone(_: &str) -> String {
    String::new()
}

fn commented(line: &str) -> String {
    format!("//{line}")
}

/// Puts the attribute of a case under a condition.
fn conditional(line: &str) -> String {
    let attribute = line
        .trim_end()
        .strip_prefix("#[")
        .and_then(|l| l.strip_suffix(']'));
    format!("#[cfg_attr(miri, {})]\n", attribute.expect("an attribute"))
}

/// What can be done to a file with any of the frameworks, which has so many `tests` and
/// `assertions`.
fn weaker(tests: usize, assertions: usize) -> Vec<Row> {
    let in_a_comment = |lines: &[&str]| format!("/*{}*/\n", lines.concat());
    let constrained = |content: &str| vec![format!("#![cfg(any())]\n{content}")];
    let cut_off = |content: &str| {
        let end = content.trim_end().rfind('\n').expect("several lines");
        vec![content[..end].to_owned()]
    };
    let at_function = |text| lines(is_function, above(text));
    let test_gone = blocks(is_start, ends, nothing);
    let test_commented = blocks(is_start, ends, in_a_comment);
    let ignored_on_miri = at_function("#[cfg_attr(miri, ignore)]");
    vec![
        ("test gone", tests, REMOVED, test_gone),
        ("test in a comment", tests, REMOVED, test_commented),
        ("ignore", tests, IGNORED, at_function("#[ignore]")),
        ("cfg", tests, CONDITIONAL, at_function("#[cfg(any())]")),
        ("cfg_attr", tests, CONDITIONAL, ignored_on_miri),
        ("panics", tests, PANICS, at_function("#[should_panic]")),
        ("cfg of the file", 1, CONDITIONAL, Box::new(constrained)),
        (
            "assertion gone",
            assertions,
            FEWER,
            lines(is_assertion, gone),
        ),
        (
            "assertion in a comment",
            assertions,
            FEWER,
            lines(is_assertion, commented),
        ),
        ("end of the file gone", 1, UNREAD, Box::new(cut_off)),
    ]
}

fn harmless() -> Vec<(&'static str, Change)> {
    let more = |content: &str| vec![format!("{content}\n#[test]\nfn more() {{}}\n")];
    vec![
        ("test renamed", lines(is_function, put("fn now_", "fn "))),
        ("test added", Box::new(more)),
        ("assertion added", lines(is_assertion, above("assert!(a);"))),
        (
            "ignore in a comment",
            lines(is_function, above("// #[ignore]")),
        ),
        (
            "other spaces",
            Box::new(|content| vec![content.replace("    ", "\t")]),
        ),
    ]
}

/// Moves each test that is not in a macro to the end of the file.
fn moved() -> (&'static str, Change) {
    let is_outside = |line: &str| line.starts_with("/// ");
    ("test moved in the file", to_the_end(is_outside, ends))
}

/// Moves each test in the macro at the end of the file to the end of the macro.
fn moved_in_macro() -> (&'static str, Change) {
    let is_inside = |line: &str| line.starts_with("    /// ");
    let marked = blocks(is_inside, ends, |lines| format!("\0{}\0", lines.concat()));
    let move_it = |content: &String| {
        let [above, block, below] = content.split('\0').collect::<Vec<_>>()[..] else {
            panic!("the block is marked twice: {content:?}");
        };
        let below = below.strip_suffix("}\n").expect("the end of the macro");
        format!("{above}{below}\n{block}}}\n")
    };
    let change = move |content: &str| marked(content).iter().map(move_it).collect();
    ("test moved in the macro", Box::new(change))
}

#[test]
fn every_way_to_weaken_a_test_of_rstest_gives_a_signal() {
    fn is_named(line: &str) -> bool {
        line.starts_with("#[case::")
    }
    fn has_values(line: &str) -> bool {
        line.contains("#[values(")
    }
    let without_first_value = |line: &str| {
        let start = line.find("#[values(").expect("values") + "#[values(".len();
        let end = start + line[start..].find(", ").expect("two values") + 2;
        line[..start].to_owned() + &line[end..]
    };
    let ignored_on_miri = lines(is_case, above("#[cfg_attr(miri, ignore)]"));
    let mut weaker = weaker(4, 6);
    weaker.extend([
        ("case gone", 8, REMOVED, lines(is_case, gone)),
        ("case in a comment", 8, REMOVED, lines(is_case, commented)),
        (
            "case ignored",
            8,
            IGNORED,
            lines(is_case, above("#[ignore]")),
        ),
        (
            "case under cfg_attr",
            8,
            CONDITIONAL,
            lines(is_case, conditional),
        ),
        ("case ignored on miri", 8, CONDITIONAL, ignored_on_miri),
        (
            "value gone",
            2,
            REMOVED,
            lines(has_values, without_first_value),
        ),
    ]);
    let mut harmless = harmless();
    let added = |line: &str| format!("{line}#[case::more(\"x\")]\n");
    let zero = put("#[values(0, ", "#[values(");
    harmless.extend([
        moved(),
        ("case renamed", lines(is_named, put("::now_", "::"))),
        (
            "case with other arguments",
            lines(is_case, put("(\"9", "(\"")),
        ),
        ("case added", lines(is_case, added)),
        ("value added", lines(has_values, zero)),
    ]);
    check_rows(RSTEST, weaker, harmless);
}

#[test]
fn every_way_to_weaken_a_test_of_test_case_gives_a_signal() {
    fn has_result(line: &str) -> bool {
        is_case(line) && line.contains(" => ")
    }
    fn is_compared(line: &str) -> bool {
        has_result(line) && !line.contains("=> panics")
    }
    fn is_named(line: &str) -> bool {
        is_case(line) && line.contains("; \"")
    }
    let with_result = |new: &'static str| {
        move |line: &str| {
            let start = line.find(" => ").expect("a result");
            let end = line.rfind("; \"").or_else(|| line.rfind(")]"));
            format!("{}{new}{}", &line[..start], &line[end.expect("the end")..])
        }
    };
    let ignored = lines(has_result, put("=> ignore ", "=> "));
    let with_reason = lines(has_result, put("=> ignore[\"slow\"] ", "=> "));
    let inconclusive = lines(has_result, put("=> inconclusive ", "=> "));
    let panics = lines(is_compared, with_result(" => panics \"a\""));
    let mut weaker = weaker(3, 3);
    weaker.extend([
        ("case gone", 10, REMOVED, lines(is_case, gone)),
        ("case in a comment", 10, REMOVED, lines(is_case, commented)),
        (
            "case under cfg_attr",
            10,
            CONDITIONAL,
            lines(is_case, conditional),
        ),
        (
            "ignore above a case",
            10,
            IGNORED,
            lines(is_case, above("#[ignore]")),
        ),
        ("case ignored", 7, IGNORED, ignored),
        ("case ignored with a reason", 7, IGNORED, with_reason),
        ("case inconclusive", 7, IGNORED, inconclusive),
        ("case panics", 6, PANICS, panics),
        ("result gone", 6, FEWER, lines(is_compared, with_result(""))),
    ]);
    let mut harmless = harmless();
    harmless.extend([
        moved(),
        ("case renamed", lines(is_named, put("; \"now ", "; \""))),
        (
            "case added",
            lines(is_case, above("#[test_case(5; \"more\")]")),
        ),
    ]);
    check_rows(TEST_CASE, weaker, harmless);
}

#[test]
fn every_way_to_weaken_a_test_of_quickcheck_gives_a_signal() {
    let is_attribute = |line: &str| line == "#[quickcheck]\n";
    let is_macro = |line: &str| line.contains("quickcheck! {");
    let returns = |line: &str| is_function(line) && line.contains(" -> ");
    let no_result = |line: &str| {
        let arrow = line.find(" -> ").expect("a result");
        format!("{} {{\n", &line[..arrow])
    };
    let mut weaker = weaker(5, 4);
    weaker.extend([
        ("attribute gone", 3, REMOVED, lines(is_attribute, gone)),
        (
            "another macro",
            1,
            REMOVED,
            lines(is_macro, put("unused! {", "quickcheck! {")),
        ),
        (
            "cfg of the macro",
            1,
            CONDITIONAL,
            lines(is_macro, above("#[cfg(any())]")),
        ),
        ("result gone", 4, FEWER, lines(returns, no_result)),
    ]);
    let mut harmless = harmless();
    harmless.extend([
        moved(),
        moved_in_macro(),
        (
            "macro with a short path",
            lines(is_macro, put("", "quickcheck::")),
        ),
        (
            "attribute with a path",
            lines(is_attribute, put("[quickcheck_macros::", "[")),
        ),
    ]);
    check_rows(QUICKCHECK, weaker, harmless);
}

#[test]
fn every_way_to_weaken_a_test_of_proptest_gives_a_signal() {
    let is_attribute = |line: &str| line.trim() == "#[test]";
    let is_macro = |line: &str| line.starts_with("proptest! {");
    let under_a_condition = lines(is_macro, above("#[cfg(any())]"));
    let mut weaker = weaker(2, 3);
    weaker.extend([
        ("attribute gone", 2, REMOVED, lines(is_attribute, gone)),
        ("cfg of the macro", 1, CONDITIONAL, under_a_condition),
    ]);
    let mut harmless = harmless();
    harmless.push(moved_in_macro());
    check_rows(PROPTEST, weaker, harmless);
}
