//! What is found in the test files of Ruby.

use nook_test_reader::{Marker, Test, Tests, language_of};

/// What is found in a file with `code`.
fn read(code: &str) -> Result<Tests, String> {
    let language = language_of("spec/a_spec.rb").expect("the language is known");
    language.tests_in(code)
}

#[track_caller]
fn names(code: &str) -> Vec<String> {
    let tests = read(code).expect(code).all.into_iter();
    tests.map(|test| test.name).collect()
}

/// The first test in a file with `code`.
#[track_caller]
fn first(code: &str) -> Test {
    let mut tests = read(code).expect(code).all;
    assert!(!tests.is_empty(), "{code}");
    tests.remove(0)
}

const TAKEN_OVER: &str = "taken over by another group (1)";

#[test]
fn files_named_like_tests_and_files_in_directories_for_tests_are_read() {
    for (path, is_read) in [
        ("spec/models/cart_spec.rb", true),
        ("test/models/cart_test.rb", true),
        ("engines/shop/test/cart_test.rb", true),
        ("app/cart_spec.rb", true),
        ("lib/cart_test.rb", true),
        ("spec/support/shared_examples.rb", true),
        ("test/test_cart.rb", true),
        ("test/interface.rb", true),
        ("app/models/cart.rb", false),
        ("lib/latest.rb", false),
        ("lib/test_cart.rb", false),
        ("contest/cart.rb", false),
        ("spec/fixtures/a_spec.rb", false),
        (".bundle/a/spec/a_spec.rb", false),
        ("test/fixtures/carts.yml", false),
        ("spec/a_spec", false),
        ("spec/a_spec.rbs", false),
    ] {
        assert_eq!(language_of(path).is_some(), is_read, "{path}");
    }
}

#[test]
fn the_examples_of_rspec_are_tests_named_after_their_groups() {
    let code = r##"
require "rails_helper"

RSpec.describe Shop::Cart, "#total", :slow, type: :model do
  let(:cart) { Cart.new }

  it "adds" do end
  specify("sums") { }
  context "with a  coupon" do
    example 'is cheaper' do end
    it { is_expected.to be_cheap }
    its(:size) { is_expected.to eq 1 }
    it("calls", &check)
  end
  [1, 2].each do |n|
    it "takes #{n}" do end
  end
  describe do
    it described_class, :slow do end
  end
  it "is not written"
  pending "is broken" do end
  skip "is slow" do end
  focus "is new" do end
  it_behaves_like "a list", 1
  include_examples "a set"
  it_should_behave_like("a bag") { let(:a) { 1 } }
end

::RSpec.feature "Orders" do
  scenario "are sent" do end
end
feature "Bills" do
  scenario "are paid" do end
end
example_group "Old" do
  it "is" do end
end
Other.describe "no" do
  a.it "no" do end
  example
  test "no"
  describe "no"
  its
end
"##;
    let of_cart = "Shop::Cart #total";
    let with_coupon = "Shop::Cart #total::with a coupon";
    let expected = [
        format!("{of_cart}::adds"),
        format!("{of_cart}::sums"),
        format!("{with_coupon}::is cheaper"),
        format!("{with_coupon}::it"),
        format!("{with_coupon}:::size"),
        format!("{with_coupon}::calls"),
        format!("{of_cart}::takes #{{n}}"),
        format!("{of_cart}::describe::described_class"),
        format!("{of_cart}::is not written"),
        format!("{of_cart}::is broken"),
        format!("{of_cart}::is slow"),
        format!("{of_cart}::is new"),
        format!("{of_cart}::it_behaves_like a list"),
        format!("{of_cart}::include_examples a set"),
        format!("{of_cart}::it_should_behave_like a bag"),
        "Orders::are sent".to_owned(),
        "Bills::are paid".to_owned(),
        "Old::is".to_owned(),
    ]
    .map(|name| name.replace("Shop::Cart", "Shop :: Cart"));
    assert_eq!(names(code), expected);
    assert_eq!(first(code).line, 7);
}

#[test]
fn the_tests_of_minitest_and_test_unit_are_methods_and_calls() {
    let code = r#"
class CartTest < ActiveSupport::TestCase
  include CartHelper
  include ListTests
  include Lint::RackTest
  include
  test "adds" do end
  test("sums") { }
  test "is not written"
  def test_total; end
  def test_short = assert(true)
  focus def test_new; end
  private def test_data; end
  protected def test_more; end
  def self.test_all; end
  def testing; end
  def contest_a; end
  %w[a b].each do |n|
    define_method("test_#{n}") { }
    define_method(:test_c) { }
    define_method("check") { }
    def test_each; end
  end
  class << self
    def test_no; end
  end
  sub_test_case "empty" do
    test "is" do end
    def test_is_too; end
  end
end
describe Cart do
  it "is" do
    def test_no; end
    expect(all).to include Lint::Tests
  end
  def test_is; end
  include ListTests
end
def test_alone; end
def make
  def test_inner; end
end
"#;
    let expected = [
        "CartTest::include ListTests",
        "CartTest::include Lint :: RackTest",
        "CartTest::adds",
        "CartTest::sums",
        "CartTest::test_total",
        "CartTest::test_short",
        "CartTest::test_new",
        "CartTest::test_#{n}",
        "CartTest:::test_c",
        "CartTest::test_each",
        "CartTest::empty::is",
        "CartTest::empty::test_is_too",
        "Cart::is",
        "Cart::test_is",
    ];
    assert_eq!(names(code), expected);
}

#[test]
fn a_test_that_something_else_takes_over_runs_only_under_a_condition() {
    for code in [
        "module ListTests\n def test_a = assert(1)\nend",
        "module ListTests\n extend ActiveSupport::Concern\n included do\n  test('a') { assert 1 }\n end\nend",
        "class ListTest\n def test_a = assert(1)\nend",
        "RSpec.shared_examples 'a list' do\n it('a') { assert 1 }\nend",
        "shared_examples_for 'a list' do\n def test_a = assert(1)\nend",
        "shared_context 'a list' do\n context 'b' do\n  it('a') { assert 1 }\n end\nend",
    ] {
        let test = first(code);
        assert_eq!(test.conditions, [TAKEN_OVER], "{code}");
        assert!(!test.is_ignored && test.assertions == 1, "{code}");
    }
    for code in [
        "module Shop\n class ListTest < Minitest::Test\n  def test_a; end\n end\nend",
        "module Shop\n RSpec.describe List do\n  it('a') { }\n end\nend",
        "class ListTest < TestCase\n [1].each { test('a') { } }\nend",
        "describe List do\n def test_a; end\nend",
        "it('a') { }",
    ] {
        assert_eq!(first(code).conditions, [""; 0], "{code}");
    }
    let made = first("def self.check(a)\n  it('a') { }\nend");
    assert_eq!(made.conditions, ["def check (1)"]);
}

#[test]
fn a_shared_group_that_is_taken_over_is_told_from_another_one() {
    let code = |name: &str| first(&format!("describe(A) {{ it_behaves_like {name} }}")).code;
    assert_ne!(code("'a'"), code("'b'"));
    assert_ne!(code("'a'"), code("'a', 1"));
    assert_ne!(code("'a'"), code("('a') { let(:b) { 1 } }"));
    let test = first("describe(A) { it_behaves_like 'a' }");
    assert!(!test.is_ignored && test.conditions.is_empty() && test.assertions == 0);
}

/// `body` in a test, and `line` before a test, in a group of `RSpec` and in a class.
fn in_a_test(body: &str) -> String {
    format!("describe A do\n  it 'a' do\n    {body}\n  end\nend\n")
}

fn in_a_group(line: &str) -> String {
    format!("describe A do\n  {line}\n  it('a') {{ }}\nend\n")
}

fn in_a_class(line: &str) -> String {
    format!("class A < B\n  {line}\n  def test_a; end\nend\n")
}

#[test]
fn a_test_is_skipped_by_its_name_its_metadata_or_a_call() {
    for skipped in [
        "xit('a') { }".to_owned(),
        "xspecify('a') { }".to_owned(),
        "xexample('a') { }".to_owned(),
        "xscenario('a') { }".to_owned(),
        "it 'a'".to_owned(),
        "it 'a' 'b'".to_owned(),
        "xdescribe(A) { it('a') { } }".to_owned(),
        "xcontext(A) { it('a') { } }".to_owned(),
        "RSpec.xdescribe(A) { it('a') { } }".to_owned(),
        "xfeature(A) { it('a') { } }".to_owned(),
        "xdescribe { it('a') { } }".to_owned(),
        "describe(A) { skip('a') { } }".to_owned(),
        "describe(A) { pending('a') { } }".to_owned(),
        "describe(A) { skip 'a' }".to_owned(),
        "it('a', :skip) { }".to_owned(),
        "xit('a', skip: true) { }".to_owned(),
        "xit('a', skip: false) { }".to_owned(),
        "it('a', :slow, :pending) { }".to_owned(),
        "it('a', skip: true) { }".to_owned(),
        "it('a', skip: 'slow') { }".to_owned(),
        "it('a', skip: :slow) { }".to_owned(),
        "it('a', :skip => true) { }".to_owned(),
        "it('a', 'skip': true) { }".to_owned(),
        "it('a', pending: 'broken') { }".to_owned(),
        "it('a', if: false) { }".to_owned(),
        "it('a', if: nil) { }".to_owned(),
        "it('a', unless: true) { }".to_owned(),
        "describe(A, skip: true) { it('a') { } }".to_owned(),
        "describe(A, :skip) { it('a') { } }".to_owned(),
        "describe(A, skip: true, if: b) { it('a') { } }".to_owned(),
        in_a_test("skip"),
        in_a_test("skip 'slow'"),
        in_a_test("skip('slow')"),
        in_a_test("pending"),
        in_a_test("pending 'broken'"),
        in_a_test("omit"),
        in_a_test("omit('slow')"),
        in_a_test("pend 'broken'"),
        in_a_test("begin\n skip\n end"),
        in_a_test("begin\n a\n ensure\n skip\n end"),
        in_a_test("(skip)"),
        in_a_group("before { skip }"),
        in_a_group("before(:all) { skip 'slow' }"),
        in_a_group("prepend_before { skip }"),
        in_a_group("append_before { skip }"),
        in_a_group("around { |test| skip }"),
        in_a_group("background { skip }"),
        in_a_group("setup do\n skip\n end"),
        in_a_class("def setup\n skip\n end"),
        in_a_class("def setup = skip"),
        in_a_class("def before_setup\n super\n skip 'slow'\n end"),
        in_a_class("def self.startup\n omit\n end"),
        "class A < B\n def test_a\n skip\n end\nend".to_owned(),
        "class A < B\n def test_a = skip\nend".to_owned(),
        "return\nit('a') { }".to_owned(),
    ] {
        let test = first(&skipped);
        assert!(test.is_ignored, "{skipped}");
        assert_eq!(test.conditions, [""; 0], "{skipped}");
    }
}

#[test]
fn what_only_looks_like_a_skip_is_none() {
    for runs in [
        "it('a') { }".to_owned(),
        "it('a', :slow, type: :model) { }".to_owned(),
        "it('a', skip: false) { }".to_owned(),
        "it('a', skip: nil) { }".to_owned(),
        "it('a', pending: false) { }".to_owned(),
        "it('a', if: true) { }".to_owned(),
        "it('a', unless: false) { }".to_owned(),
        "describe(A, skip: false) { it('a') { } }".to_owned(),
        // The name of a method.
        "describe(:skip) { it('a') { } }".to_owned(),
        "it(:skip) { }".to_owned(),
        "describe(A, 'skip') { it('a') { } }".to_owned(),
        "test('a') { }".to_owned(),
        "it('a', &check)".to_owned(),
        in_a_test("orders.skip(1); Order.pending; list.skip"),
        in_a_test("expect(pending).to eq skip"),
        in_a_test("skip = 1; a if pending; pending ? a : b; a == skip; skip && a"),
        in_a_test("'skip' # skip"),
        in_a_test("skipped; skip_it 1; return"),
        in_a_test("a <<~TEXT\n skip\n TEXT"),
        in_a_group("def helper = skip"),
        in_a_group("def self.helper\n skip\n end"),
        in_a_test("a while skip"),
        // About another test.
        "describe(A) { it('a') { }; it('b') { skip } }".to_owned(),
        "describe(A) { it('a') { }; xit('b') { } }".to_owned(),
        "describe(A) { it('a') { }; xdescribe { it('b') { } } }".to_owned(),
        "describe(A) { it('a') { }; skip('b') { } }".to_owned(),
        "describe(A) { it('a') { }; describe { before { skip } } }".to_owned(),
        in_a_class("def teardown_all\n skip\n end"),
        in_a_class("def skip; end"),
        "class A < B\n return\n def test_a; end\nend".to_owned(),
        "def a\n return\nend\nit('a') { }".to_owned(),
        "a { return }\nit('a') { }".to_owned(),
    ] {
        let test = first(&runs);
        assert!(!test.is_ignored, "{runs}");
        assert_eq!(test.conditions, [""; 0], "{runs}");
    }
}

/// The first test of `code` has these `conditions` and is not skipped.
#[track_caller]
fn check_conditions(code: &str, conditions: &[&str]) {
    let test = first(code);
    let expected: Vec<_> = conditions
        .iter()
        .map(|text| format!("{text} (1)"))
        .collect();
    assert_eq!(test.conditions, expected, "{code}");
    assert!(!test.is_ignored, "{code}");
}

#[test]
fn metadata_and_calls_that_name_a_condition_are_conditions() {
    for (code, condition) in [
        ("it('a', if: b) { }".to_owned(), "if b"),
        ("it('a', :if => b > 1) { }".to_owned(), "if b > 1"),
        (
            "it('a', unless: ENV['CI']) { }".to_owned(),
            "unless ENV [ ' CI ' ]",
        ),
        ("it('a', skip: b) { }".to_owned(), "skip b"),
        ("it('a', pending: b?) { }".to_owned(), "pending b?"),
        ("describe(A, if: b) { it('a') { } }".to_owned(), "if b"),
        (
            "context('c', unless: b) { it('a') { } }".to_owned(),
            "unless b",
        ),
        (in_a_test("omit_if(b)"), "omit_if ( b )"),
        (in_a_test("omit_unless b"), "omit_unless b"),
        (
            in_a_test("skip_until 2030, 1, 1"),
            "skip_until 2030 , 1 , 1",
        ),
        (in_a_group("before { omit_if b }"), "omit_if b"),
    ] {
        check_conditions(&code, &[condition]);
    }
}

#[test]
fn what_a_test_or_a_skip_is_in_is_a_condition() {
    let test = "it('a') { }";
    for (code, conditions) in [
        (format!("if b\n {test}\nend"), &["if b"][..]),
        (format!("{test} if b"), &["if b"]),
        (format!("{test} unless b"), &["unless b"]),
        (format!("unless b\n {test}\nend"), &["unless b"]),
        (format!("if b\nelse\n {test}\nend"), &["if b else"]),
        (
            format!("if b\nelsif c\n {test}\nend"),
            &["if b else", "if c"],
        ),
        (format!("if b\n describe(A) {{ {test} }}\nend"), &["if b"]),
        (
            format!("case b\nwhen 1, 2 then {test}\nend"),
            &["when 1, 2"],
        ),
        (
            format!("case b\nwhen 1\nelse {test}\nend"),
            &["case b else"],
        ),
        (format!("case\nwhen c\nelse {test}\nend"), &["case  else"]),
        (format!("case b\nin [c] then {test}\nend"), &["when [ c ]"]),
        (format!("case b\nin 1\nelse {test}\nend"), &["case b else"]),
        (format!("begin\n b\nrescue C\n {test}\nend"), &["rescue"]),
        (
            "if b\n class A < B\n  def test_a; end\n end\nend".to_owned(),
            &["if b"],
        ),
        (
            "class A < B\n def test_a; end if b\nend".to_owned(),
            &["if b"],
        ),
        (
            "describe(A) { it_behaves_like 'a' if b }".to_owned(),
            &["if b"],
        ),
        (in_a_test("skip if b"), &["skipped in if b"]),
        (in_a_test("skip 'c' if b"), &["skipped in if b"]),
        (in_a_test("pending unless b"), &["skipped in unless b"]),
        (in_a_test("if b\n skip\n end"), &["skipped in if b"]),
        (
            in_a_test("if b\n else\n skip\n end"),
            &["skipped in if b else"],
        ),
        (in_a_test("b ? skip : c"), &["skipped in if b"]),
        (in_a_test("b ? c : skip"), &["skipped in if b else"]),
        (in_a_test("b || skip"), &["skipped in b ||"]),
        (in_a_test("b && skip('c')"), &["skipped in b &&"]),
        (in_a_test("b or skip"), &["skipped in b or"]),
        (in_a_test("b and skip"), &["skipped in b and"]),
        (in_a_test("b rescue skip"), &["skipped in rescue"]),
        (in_a_test("while b do skip end"), &["skipped in a loop"]),
        (in_a_test("until b do skip end"), &["skipped in a loop"]),
        (in_a_test("for b in c do skip end"), &["skipped in a loop"]),
        (in_a_test("skip while b"), &["skipped in a loop"]),
        (in_a_test("skip('c') until b"), &["skipped in a loop"]),
        (in_a_test("b.each { skip }"), &["skipped in each"]),
        (in_a_test("b = -> { skip }"), &["skipped in lambda"]),
        (in_a_group("before { skip if b }"), &["skipped in if b"]),
        (in_a_group("let(:b) { skip 'c' }"), &["skipped in let"]),
        (in_a_group("after { skip }"), &["skipped in after"]),
        (
            in_a_class("def setup\n skip unless b\n end"),
            &["skipped in unless b"],
        ),
        (format!("return if b\n{test}"), &["skipped in if b"]),
    ] {
        check_conditions(&code, conditions);
    }
    for code in [
        format!("[1].each {{ {test} }}"),
        format!("begin\n {test}\nrescue C\n b\nend"),
        format!("begin\n b\nrescue C\n c\nelse\n {test}\nend"),
        format!("b = {test}"),
        in_a_test("a if skip_it; a + skipped"),
    ] {
        assert_eq!(first(&code).conditions, [""; 0], "{code}");
    }
    for asked in [
        "b if skip('c')",
        "skip('c') ? a : b",
        "skip('c') || a",
        "a == skip('c')",
        "a(skip('c'))",
        "case b\n when skip('c') then d\n end",
        "begin\n a\n rescue skip('c')\n b\n end",
        "skip('c') rescue b",
    ] {
        let test = first(&in_a_test(asked));
        assert!(test.is_ignored, "{asked}");
        assert_eq!(test.conditions, [""; 0], "{asked}");
    }
}

#[test]
fn what_is_focused_is_known_with_its_name() {
    for (code, name, line) in [
        ("fit('a') { }", "a", 1),
        ("fspecify('a') { }", "a", 1),
        ("fexample('a') { }", "a", 1),
        ("fscenario('a') { }", "a", 1),
        ("fdescribe(A) { it('b') { } }", "A", 1),
        ("RSpec.fcontext(A) { }", "A", 1),
        ("ffeature('a') { }", "a", 1),
        ("describe(A) { focus('a') { } }", "A::a", 1),
        ("it('a', focus: true) { }", "a", 1),
        ("it('a', :focus) { }", "a", 1),
        ("fit('a', focus: true) { }", "a", 1),
        ("fit('a', focus: false) { }", "a", 1),
        ("it('a', :focus => a?) { }", "a", 1),
        ("describe(A, :focus) { }", "A", 1),
        ("class A < B\n focus\n def test_a; end\nend", "A::test_a", 3),
        ("class A < B\n focus def test_a; end\nend", "A::test_a", 2),
        ("class A < B\n focus; test('a') { }\nend", "A::a", 2),
        ("class A < B\n  focus\n\n  test 'a' do end\nend", "A::a", 4),
    ] {
        let tests = read(code).unwrap();
        let found: Vec<_> = { tests.focused.iter() }
            .map(|focus| (&*focus.name, focus.line))
            .collect();
        assert_eq!(found, [(name, line)], "{code}");
        assert!(tests.all.iter().all(|test| !test.is_ignored), "{code}");
    }
    for code in [
        "it('a') { }",
        "it('a', focus: false) { }",
        "it('a', :slow, type: :focus) { }",
        "describe(:focus) { it('focus') { } }",
        "feature('a') { xit('b') { } }",
        "class A < B\n refocus\n def test_a; end\nend",
        "class A < B\n focus\n def helper; end\n def test_a; end\nend",
        "it('a') { focus('b') { } }",
    ] {
        assert_eq!(read(code).unwrap().focused, [], "{code}");
    }
}

#[test]
fn what_skips_a_group_is_a_marker_with_its_line_and_what_it_adds() {
    let code = "\
RSpec.describe Cart, if: a do
  before { skip if b }

  xcontext 'c' do
    it('d') { }
  end

  it('e') { }
end
it('f') { }
";
    let marker = |line, conditions: &[&str]| Marker {
        line,
        conditions: conditions.iter().map(ToString::to_string).collect(),
    };
    let of_cart = marker(1, &["if a (1)"]);
    let before = marker(2, &["skipped in if b (1)"]);
    let tests = read(code).unwrap().all;
    let markers: Vec<_> = tests.iter().map(|test| &*test.markers).collect();
    assert_eq!(
        markers,
        [
            &[marker(4, &[]), of_cart.clone(), before.clone()][..],
            &[of_cart, before][..],
            &[],
        ]
    );
}

#[test]
fn assertions_are_counted_wherever_they_are_in_the_test() {
    for (body, count) in [
        ("expect(a).to eq 1; expect(a).not_to be_nil", 2),
        ("expect { a }.to_not raise_error", 1),
        ("expect(a).to(eq(1)).and be_b", 1),
        ("is_expected.to be_a; is_expected.not_to be_b", 2),
        ("expect do\n a\n end.to change { b }.by(1)", 1),
        ("a.should == 1; a.should_not be_nil; should be_b", 3),
        ("assert a; assert_equal 1, a; assert_not a", 3),
        ("refute a; refute_nil a; flunk; flunk 'b'", 4),
        ("assert_difference('A.count') { a }", 1),
        ("assert_raises(A) { a }", 1),
        (
            "_(a).must_equal 1; a.wont_be_nil; expect(a).must_be :>, 1",
            3,
        ),
        ("expect_offense(a); page.assert_text 'b'; assert_valid", 3),
        ("[1].each { |a| assert a if b }", 1),
        // These check nothing.
        ("expect(a); expect(a).b; is_expected", 0),
        ("a.to eq(1); a.not_to b; allow(a).to receive(:b)", 0),
        ("asserts; refuted; assertions; must; mustard_a; expected", 0),
        ("'assert a' # assert a", 0),
        ("def check = assert(a)", 0),
        ("f(assert_a, flunk)", 0),
    ] {
        assert_eq!(first(&in_a_test(body)).assertions, count, "{body}");
    }
    assert_eq!(first(&in_a_group("before { assert a }")).assertions, 0);
}

#[test]
fn the_code_does_not_depend_on_its_format_the_name_or_the_metadata() {
    let plain = first("it('a') { b(1, 'c d') }").code;
    let other = "it 'other', :slow, type: :b do\nend\n";
    assert_ne!(first(other).code, plain);
    let other = "it 'other', :slow, type: :b {\n    # Why.\n    b(1,\n      'c d')\n}";
    let other = other.replace(":b {", ":b do").replace('}', "end");
    let same = "it 'a' do b(1, 'c d') end";
    assert_eq!(first(&other).code, first(same).code);
    assert_ne!(first("it('a') { b(1, 'c  d') }").code, plain);

    let method = |method: &str| first(&format!("class A < B\n{method}\nend")).code;
    let plain = method("def test_a\nb(1)\nend");
    assert_eq!(method("def test_c\n  b(1) # Why.\nend"), plain);
    assert_ne!(method("def test_c\n  b(2)\nend"), plain);
    assert_ne!(method("def test_a(c = 1)\nb(1)\nend"), plain);

    let heredoc = |text: &str| first(&in_a_test(&format!("a <<~TEXT\n {text}\n TEXT"))).code;
    assert_ne!(heredoc("b"), heredoc("c"));
}

#[test]
fn a_name_is_on_one_line_and_without_its_quotes() {
    for (name, expected) in [
        ("'it\\'s'", "it\\'s"),
        ("%q(a b)", "a b"),
        ("\"a #{b} c\"", "a #{b} c"),
        ("\"a\n   b\"", "a b"),
        ("''", ""),
        (":a", ":a"),
    ] {
        assert_eq!(names(&format!("it({name}) {{ }}")), [expected], "{name}");
    }
}

#[test]
fn the_syntax_of_new_versions_is_read() {
    let code = r#"
# frozen_string_literal: true
RSpec.describe Data do
  it "matches" do
    point = Data.define(:x, :y).new(x: 1, y:)
    case point
    in { x: Integer => x, y: } if x > 1
      puts(<<~A, <<~B)
        a #{x}
      A
        b
      B
    end
    [1].map { it + 1 }.map { _1 * 2 }
    a&.b => { c: }
    f(*, **, &)
    expect(x).to eq 1
  end
end
__END__
it "is no code" do
"#;
    assert_eq!(names(code), ["Data::matches"]);
    assert_eq!(first(code).assertions, 1);
}

#[test]
fn a_file_that_cannot_be_read_says_why() {
    let error = read("describe A do\n  it 'a' do\n").unwrap_err();
    assert!(
        error.starts_with("it is not valid Ruby near line "),
        "{error}"
    );
}
