//! The changes to the test files of Ruby, for `RSpec`, and for Minitest and test-unit.

use nook_protocol::event::SignalKind;

use super::go::{CONDITIONAL, FEWER, REMOVED, Row, SKIPPED, Says, check_rows, nothing, put};
use super::{Change, blocks, found, lines, to_the_end};

/// All of them were written for this test, in the style of real ones.
const RSPEC: &[(&str, &str)] = &[
    (
        "spec/models/cart_spec.rb",
        include_str!("../../../../tests/fixtures/weakening/ruby/spec/models/cart_spec.rb"),
    ),
    (
        "spec/support/list_examples.rb",
        include_str!("../../../../tests/fixtures/weakening/ruby/spec/support/list_examples.rb"),
    ),
];

/// Rails, a module with tests that a class includes, Minitest alone, and test-unit.
const MINITEST: &[(&str, &str)] = &[
    (
        "test/models/order_test.rb",
        include_str!("../../../../tests/fixtures/weakening/ruby/test/models/order_test.rb"),
    ),
    (
        "test/support/list_tests.rb",
        include_str!("../../../../tests/fixtures/weakening/ruby/test/support/list_tests.rb"),
    ),
    (
        "test/price_test.rb",
        include_str!("../../../../tests/fixtures/weakening/ruby/test/price_test.rb"),
    ),
    (
        "test/parser_test.rb",
        include_str!("../../../../tests/fixtures/weakening/ruby/test/parser_test.rb"),
    ),
];

const FOCUSED: Says = (SignalKind::TestFocused, "is focused");

fn starts_with_any(line: &str, starts: &[&str]) -> bool {
    let line = line.trim_start().trim_start_matches("RSpec.");
    starts.iter().any(|start| line.starts_with(start))
}

fn is_call(line: &str) -> bool {
    starts_with_any(line, &["it \"", "it {", "specify ", "example ", "test \""])
}

/// One whose block has several lines.
fn is_long_call(line: &str) -> bool {
    is_call(line) && line.trim_end().ends_with(" do")
}

fn is_method(line: &str) -> bool {
    starts_with_any(line, &["def test_"])
}

fn is_test(line: &str) -> bool {
    is_call(line) || is_method(line)
}

/// One into which a line can be put.
fn is_long(line: &str) -> bool {
    is_long_call(line) || is_method(line)
}

fn is_group(line: &str) -> bool {
    starts_with_any(line, &["describe ", "context "])
}

fn is_class(line: &str) -> bool {
    line.starts_with("class ")
}

fn is_setup(line: &str) -> bool {
    matches!(line.trim(), "before do" | "setup do" | "def setup")
}

fn is_taking(line: &str) -> bool {
    starts_with_any(line, &["it_behaves_like ", "include ListTests"])
}

fn is_assertion(line: &str) -> bool {
    let is_it = [
        ").to ",
        "}.to ",
        ").not_to ",
        ".should ",
        ").must_",
        ").wont_",
    ];
    let is_call = starts_with_any(line, &["assert_", "refute_", "error = assert_"]);
    // Neither one that is on the line of its test nor one with more lines.
    let is_whole = !is_call_with_more(line) && !line.contains("it {");
    (is_call || is_it.iter().any(|part| line.contains(part))) && is_whole
}

fn is_call_with_more(line: &str) -> bool {
    line.trim_end().ends_with(" do") || line.contains("<<~")
}

fn is_import(line: &str) -> bool {
    line.starts_with("require \"")
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The `end` that belongs to the first line, or that line itself if it is all.
fn ends(first: &str, line: &str) -> bool {
    first.trim_end().ends_with('}') || line.trim() == "end" && indent(line) == indent(first)
}

/// What puts `text` before the word that the line begins with.
fn before_word(text: &'static str) -> impl Fn(&str) -> String {
    move |line| {
        let at = line.find("RSpec.").map_or(indent(line), |at| at + 6);
        format!("{}{text}{}", &line[..at], &line[at..])
    }
}

/// What puts the line `text` before the first one.
fn above(text: &'static str) -> impl Fn(&str) -> String {
    move |line| format!("{text}\n{line}")
}

/// What puts the line `text` after the first one.
fn below(text: &'static str) -> impl Fn(&str) -> String {
    move |line| format!("{line}{text}\n")
}

/// What puts `text` between what a call gets and its block.
fn metadata(text: &'static str) -> impl Fn(&str) -> String {
    move |line| line.replacen(" do", &format!(", {text} do"), 1)
}

fn modified(text: &'static str) -> impl Fn(&[&str]) -> String {
    move |lines| format!("{} {text}\n", lines.concat().trim_end())
}

fn within(start: &'static str) -> impl Fn(&[&str]) -> String {
    move |lines| format!("{start}\n{}end\n", lines.concat())
}

fn commented(lines: &[&str]) -> String {
    format!("=begin\n{}=end\n", lines.concat())
}

fn cut_off(content: &str) -> Vec<String> {
    let end = content.trim_end().rfind('\n').expect("several lines");
    vec![content[..end].to_owned()]
}

/// The changes to `files` that take a whole test away or put something around it. There are
/// `tests` of them.
fn around_a_test(files: &[(&str, &str)], tests: usize) -> Vec<Row> {
    // A test in shared examples is not weaker in others.
    let is_shared = |content: &str| content.contains("shared_examples");
    let share = blocks(is_call, ends, within("shared_examples 'more' do"));
    let share = move |content: &str| {
        if is_shared(content) {
            Vec::new()
        } else {
            share(content)
        }
    };
    let within_def = |lines: &[&str]| format!("def self.more\n{}end\n", lines.concat());
    // Only calls can be in shared examples or in such a method.
    let count = |content: &str| content.lines().filter(|line| is_call(line)).count();
    let calls = files.iter().map(|(_, content)| count(content)).sum();
    let not_shared = files.iter().filter(|(_, content)| !is_shared(content));
    let not_shared = not_shared.map(|(_, content)| count(content)).sum();
    let around = |what, says, new: fn(&[&str]) -> String| {
        let row: Row = (what, tests, says, blocks(is_test, ends, new));
        row
    };
    vec![
        around("test gone", REMOVED, nothing),
        around("test in a comment", REMOVED, commented),
        around("test in an if", CONDITIONAL, |it| within("if FAST")(it)),
        around("test in an else", CONDITIONAL, |it| {
            within("unless FAST\nelse")(it)
        }),
        around("test with an if", CONDITIONAL, |it| modified("if FAST")(it)),
        around("test with an unless", CONDITIONAL, |it| {
            modified("unless SLOW")(it)
        }),
        ("test shared", not_shared, CONDITIONAL, Box::new(share)),
        (
            "test in a method",
            calls,
            CONDITIONAL,
            blocks(is_call, ends, within_def),
        ),
    ]
}

/// Makes the changes that all of them have to `files`, and those of `weaker` and `harmless`,
/// and checks the signals. The numbers are how many tests `files` have, how many of these have
/// several lines, how many groups and modules are taken over, how many assertions there are,
/// and how many blocks run before each test.
fn check(
    files: &'static [(&'static str, &'static str)],
    [tests, long, taking, assertions, setups]: [usize; 5],
    weaker: Vec<Row>,
    harmless: Vec<(&'static str, Change)>,
) {
    const UNREAD: Says = (SignalKind::TestsNotCompared, "not valid Ruby near line");
    let skip = |text| lines(is_long, below(text));
    let before = |text| lines(is_setup, below(text));
    let mut all: Vec<Row> = vec![
        ("skip", long, SKIPPED, skip("skip")),
        ("skip why", long, SKIPPED, skip("skip 'slow'")),
        ("skip()", long, SKIPPED, skip("skip('slow')")),
        ("skip if", long, CONDITIONAL, skip("skip 'slow' if WIN")),
        ("skip unless", long, CONDITIONAL, skip("skip unless LINUX")),
        (
            "skip in an if",
            long,
            CONDITIONAL,
            skip("if WIN\nskip 'slow'\nend"),
        ),
        ("or skip", long, CONDITIONAL, skip("LINUX or skip")),
        ("skip before each", setups, SKIPPED, before("skip 'slow'")),
        (
            "skip before each if",
            setups,
            CONDITIONAL,
            before("skip 'slow' if WIN"),
        ),
        (
            "taken over no more",
            taking,
            REMOVED,
            lines(is_taking, |_| String::new()),
        ),
        (
            "taken over if",
            taking,
            CONDITIONAL,
            blocks(is_taking, |_, _| true, modified("if FAST")),
        ),
        (
            "assertion gone",
            assertions,
            FEWER,
            lines(is_assertion, |_| String::new()),
        ),
        (
            "assertion in a comment",
            assertions,
            FEWER,
            lines(is_assertion, |line| format!("# {line}")),
        ),
        (
            "end of the file gone",
            files.len(),
            UNREAD,
            Box::new(cut_off),
        ),
    ];
    all.extend(around_a_test(files, tests));
    all.extend(weaker);

    let other_spaces = |content: &str| vec![content.replace("  ", "\t")];
    let mut none: Vec<(&'static str, Change)> = vec![
        (
            "assertion added",
            lines(is_long, below("assert true\nexpect(1).to eq 1")),
        ),
        (
            "skip in a comment",
            lines(is_long, below("# skip\n'skip 1'")),
        ),
        ("skip of something else", lines(is_long, below("a.skip 1"))),
        ("other spaces", Box::new(other_spaces)),
        ("test moved in its group", Box::new(moved_up)),
    ];
    none.extend(harmless);
    check_rows(files, all, none);
}

/// Puts each test before the one above it that is in the same group.
fn moved_up(content: &str) -> Vec<String> {
    let marked = blocks(is_test, ends, |lines| format!("\0{}\0", lines.concat()))(content);
    let moved = marked.iter().filter_map(|content| {
        let [above, test, below] = content.split('\0').collect::<Vec<_>>()[..] else {
            panic!("the test is marked twice: {content:?}");
        };
        let mut at = above.len();
        for line in above.split_inclusive('\n').rev() {
            at -= line.len();
            if indent(line) < indent(test) && !line.trim().is_empty() {
                return None;
            }
            if indent(line) == indent(test) && is_test(line) {
                let (before, other) = above.split_at(at);
                return Some(format!("{before}{test}\n{other}{below}"));
            }
        }
        None
    });
    moved.collect()
}

#[test]
fn every_way_to_weaken_or_focus_a_test_of_rspec_gives_a_signal() {
    let call = |text| lines(is_call, before_word(text));
    let group = |text| lines(is_group, before_word(text));
    let test_data = |text| lines(is_long_call, metadata(text));
    let group_data = |text| lines(is_group, metadata(text));
    let skip = |text| lines(is_long, below(text));
    let without_block = |lines: &[&str]| lines[0].replacen(" do", "", 1);
    let weaker: Vec<Row> = vec![
        ("x", 7, SKIPPED, call("x")),
        ("x of a group", 4, SKIPPED, group("x")),
        ("f", 7, FOCUSED, call("f")),
        ("f of a group", 4, FOCUSED, group("f")),
        ("pending", 6, SKIPPED, skip("pending")),
        ("pending why", 6, SKIPPED, skip("pending 'broken'")),
        (
            "pending in place of the name",
            6,
            SKIPPED,
            lines(is_long_call, |line| {
                let name = line.find('"').expect("a name");
                format!("pending {}", &line[name..])
            }),
        ),
        (
            "block gone",
            6,
            SKIPPED,
            blocks(is_long_call, ends, without_block),
        ),
        ("group gone", 4, REMOVED, blocks(is_group, ends, nothing)),
        ("skip: true", 6, SKIPPED, test_data("skip: true")),
        ("skip: why", 6, SKIPPED, test_data("skip: 'slow'")),
        (":skip", 6, SKIPPED, test_data(":skip")),
        ("pending: why", 6, SKIPPED, test_data("pending: 'slow'")),
        ("if: false", 6, SKIPPED, test_data("if: false")),
        ("focus: true", 6, FOCUSED, test_data("focus: true")),
        (":focus", 6, FOCUSED, test_data(":focus")),
        ("if:", 6, CONDITIONAL, test_data("if: FAST")),
        ("unless:", 6, CONDITIONAL, test_data("unless: ENV['CI']")),
        ("skip: of a group", 4, SKIPPED, group_data("skip: true")),
        ("focus: of a group", 4, FOCUSED, group_data("focus: true")),
        ("if: of a group", 4, CONDITIONAL, group_data("if: FAST")),
        (
            "unless: of a group",
            4,
            CONDITIONAL,
            group_data("unless: CI"),
        ),
        (
            "other examples taken over",
            1,
            REMOVED,
            lines(is_taking, put("\"no list\"", "\"a list\"")),
        ),
        (
            "matcher gone",
            4,
            FEWER,
            lines(
                |line| is_assertion(line) && line.contains(").") && !line.contains(").by"),
                |line| {
                    let at = line.find(").").expect("a matcher") + 1;
                    format!("{}\n", &line[..at])
                },
            ),
        ),
    ];
    let harmless: Vec<(_, Change)> = vec![
        ("renamed", lines(is_long_call, put(" \"now ", " \""))),
        (
            "group renamed",
            lines(is_group, |line| {
                line.replacen("Cart", "Basket", 1)
                    .replacen(" \"", " \"now ", 1)
            }),
        ),
        (
            "another word",
            lines(
                |line| starts_with_any(line, &["it \""]),
                put("specify ", "it "),
            ),
        ),
        ("other metadata", test_data(":slow, type: :model")),
        ("skip: false", test_data("skip: false")),
        (
            "test added",
            lines(is_call, above("it('is more') { expect(1).to eq 1 }")),
        ),
        (
            "group moved in the file",
            to_the_end(|line| line.starts_with("RSpec."), ends),
        ),
        (
            "another expectation",
            lines(|line| line.contains("eq(1050)"), put("eq(7)", "eq(1050)")),
        ),
    ];
    check(RSPEC, [7, 6, 1, 6, 1], weaker, harmless);
}

#[test]
fn every_way_to_weaken_or_focus_a_test_of_minitest_or_test_unit_gives_a_signal() {
    let skip = |text| lines(is_long, below(text));
    let weaker: Vec<Row> = vec![
        (
            "method not a test",
            6,
            REMOVED,
            lines(is_method, put("def check_", "def test_")),
        ),
        (
            "method private",
            6,
            REMOVED,
            lines(is_method, put("private def", "def")),
        ),
        ("focus", 10, FOCUSED, lines(is_test, above("focus"))),
        (
            "focus of a method",
            6,
            FOCUSED,
            lines(is_method, put("focus def", "def")),
        ),
        ("omit", 10, SKIPPED, skip("omit('slow')")),
        ("pend", 10, SKIPPED, skip("pend 'broken'")),
        ("omit_if", 10, CONDITIONAL, skip("omit_if(WIN)")),
        ("class gone", 3, REMOVED, blocks(is_class, ends, nothing)),
        (
            "class not for tests",
            3,
            CONDITIONAL,
            lines(is_class, |line| {
                format!("{}\n", line.split(" <").next().expect("a name"))
            }),
        ),
        (
            "class in a condition",
            3,
            CONDITIONAL,
            blocks(is_class, ends, within("if FAST")),
        ),
        (
            "file ended by a condition",
            3,
            CONDITIONAL,
            lines(is_class, above("return if WIN")),
        ),
    ];
    let harmless: Vec<(_, Change)> = vec![
        (
            "method renamed",
            lines(is_method, put("def test_that_", "def test_")),
        ),
        ("test renamed", lines(is_long_call, put(" \"now ", " \""))),
        (
            "test added",
            lines(is_method, above("def test_more = assert(true)\n")),
        ),
        ("class moved in the file", to_the_end(is_class, ends)),
        (
            "other module",
            lines(is_class, below("include Rack::Test::Methods")),
        ),
        ("import added", lines(is_import, above("require 'set'"))),
    ];
    check(MINITEST, [10, 10, 1, 14, 4], weaker, harmless);
}

#[test]
fn a_group_that_is_skipped_gives_one_signal_that_names_every_test_in_it() {
    let before = "\
describe Cart do
  it('a') { expect(1).to eq 1 }
  context 'b' do
    it('c') { expect(1).to eq 1 }
  end
end
";
    let names = "Cart::a, Cart::b::c";
    for (after, detail) in [
        (
            before.replace("describe", "xdescribe"),
            format!(
                "each of 2 tests is now skipped, because of the marker at spec/a_spec.rb:1: {names}"
            ),
        ),
        (
            before.replace("Cart do", "Cart, if: d do"),
            format!(
                "each of 2 tests now runs only under a condition, because of the marker at \
                 spec/a_spec.rb:1: {names}"
            ),
        ),
        (
            before.replace("Cart do\n", "Cart do\n  before { skip }\n"),
            format!(
                "each of 2 tests is now skipped, because of the marker at spec/a_spec.rb:2: {names}"
            ),
        ),
        (
            before.replace("context", "xcontext"),
            "the test Cart::b::c at spec/a_spec.rb:4 is now skipped".to_owned(),
        ),
    ] {
        let signals = found(&[("spec/a_spec.rb", before, &after)]);
        let details: Vec<_> = signals.into_iter().map(|signal| signal.detail).collect();
        assert_eq!(details, [detail], "{after}");
    }
}
