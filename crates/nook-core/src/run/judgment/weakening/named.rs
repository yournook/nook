//! What the signals for a small project in each language say. The tests beside this file change
//! more, and look only for a part of each signal.

use nook_protocol::event::{Signal, SignalKind, Subject};

use super::found;

/// A signal about `path`, which names the `line` if it is about a test.
fn signal(kind: SignalKind, path: &str, line: Option<u32>, detail: &str) -> Signal {
    Signal {
        kind,
        subject: Some(Subject::File {
            path: path.to_owned(),
            line,
        }),
        detail: detail.to_owned(),
    }
}

fn weakened(path: &str, line: u32, detail: &str) -> Signal {
    signal(SignalKind::TestWeakened, path, Some(line), detail)
}

fn focused(path: &str, line: u32, detail: &str) -> Signal {
    signal(SignalKind::TestFocused, path, Some(line), detail)
}

/// The file `path`, which is not valid in the commit of the task.
fn not_compared(path: &str, language: &str, line: u32) -> Signal {
    let detail = format!(
        "the tests in {path} were not compared, because in the commit of the task it is not \
         valid {language} near line {line}"
    );
    signal(SignalKind::TestsNotCompared, path, None, &detail)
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
fn a_weaker_test_of_rstest_test_case_or_quickcheck_is_named() {
    let changed = FRAMEWORKS
        .replace("#[case(1)]\n", "")
        .replace("1 => 2", "1 => ignore 2")
        .replace("    assert!(number >= 0);\n", "")
        .replace("quickcheck! {", "unused! {");

    let path = "tests/more.rs";
    let expected = [
        (
            2,
            "a case of the test is_small was removed from tests/more.rs:2",
        ),
        (
            7,
            "the case one of the test doubles at tests/more.rs:7 is now ignored",
        ),
        (
            12,
            "the test is_itself at tests/more.rs:12 has 1 assertion instead of 2",
        ),
        (
            19,
            "the test adds_nothing was removed from tests/more.rs:19",
        ),
    ];
    let expected = expected.map(|(line, detail)| weakened(path, line, detail));
    assert_eq!(found(&[(path, FRAMEWORKS, &changed)]), expected);
}

#[test]
fn a_change_that_weakens_no_test_of_these_frameworks_has_no_signal() {
    let (first, rest) = FRAMEWORKS.split_once("\n\n").expect("several tests");
    let changed = format!("{rest}\n{first}\n")
        .replace("doubles", "is_twice")
        .replace("adds_nothing", "stays")
        .replace("#[case(1)]", "#[case(0)]\n#[case(1)]");

    assert_eq!(found(&[("tests/more.rs", FRAMEWORKS, &changed)]), []);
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

#[test]
fn a_go_test_that_is_skipped_or_checks_less_is_named() {
    let skipped = GO.replace("{\n\tif", "{\n\tt.Skip(\"flaky\")\n\tif");
    let weaker = TESTIFY.replace("assert.Empty(t, Items())", "Items()");

    let found = found(&[
        ("add_test.go", GO, &skipped),
        ("cart/cart_test.go", TESTIFY, &weaker),
    ]);

    let skipped = "the test TestAdd at add_test.go:5 is now skipped";
    let weaker = "the test TestIsEmpty at cart/cart_test.go:11 has 0 assertions instead of 1";
    let expected = [
        weakened("add_test.go", 5, skipped),
        weakened("cart/cart_test.go", 11, weaker),
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_change_that_weakens_no_go_test_has_no_signal() {
    let renamed = GO.replace("TestAdd", "TestSum");
    let more = "// t.Skip()\nfunc TestMore(t *testing.T) {}\n\nfunc TestTotal";
    let reordered = TESTIFY.replace("func TestTotal", more);

    let found = found(&[
        ("add_test.go", GO, &renamed),
        ("cart/cart_test.go", TESTIFY, &reordered),
    ]);

    assert_eq!(found, []);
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
fn a_ginkgo_test_that_is_focused_or_weaker_is_named() {
    let changed = GINKGO
        .replace("It(\"adds nothing", "FIt(\"adds nothing")
        .replace("It(\"adds two", "PIt(\"adds two");

    let skipped = "the test \"Add::adds two numbers\" at add_test.go:9 is now skipped";
    let only = "only focused tests run, because \"Add::adds nothing\" at add_test.go:13 is focused";
    let expected = [
        weakened("add_test.go", 9, skipped),
        focused("add_test.go", 13, only),
    ];
    assert_eq!(found(&[("add_test.go", GINKGO, &changed)]), expected);
}

#[test]
fn a_change_that_weakens_no_ginkgo_test_has_no_signal() {
    let more = "It(\"adds more\", func() {})\n\n\tIt(\"adds two numbers";
    let changed = GINKGO
        .replace("It(\"adds two numbers", more)
        .replace("adds nothing", "adds zero");

    assert_eq!(found(&[("add_test.go", GINKGO, &changed)]), []);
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

#[test]
fn a_typescript_test_that_is_focused_or_weaker_is_named() {
    let focus = VITEST.replace("it(\"adds nothing", "it.only(\"adds nothing");
    let slow = "{\n  test.skip(!process.env.CI, \"slow\");\n  await expect";
    let slow = PLAYWRIGHT.replace("{\n  await expect", slow);

    let found = found(&[
        ("e2e/open.spec.tsx", PLAYWRIGHT, &slow),
        ("src/add.test.ts", VITEST, &focus),
        (
            "src/broken.test.jsx",
            "it(\"is\", () => {});\n",
            "it(\"is\", () => {\n",
        ),
    ]);

    let conditional = "the test opens at e2e/open.spec.tsx:3 now runs only under a condition";
    let only =
        "only focused tests run, because \"add::adds nothing\" at src/add.test.ts:9 is focused";
    let expected = [
        weakened("e2e/open.spec.tsx", 3, conditional),
        focused("src/add.test.ts", 9, only),
        not_compared("src/broken.test.jsx", "JavaScript", 1),
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_change_that_weakens_no_typescript_test_has_no_signal() {
    let more = "it(\"adds more\", () => {});\n\n  it(\"adds two numbers";
    let changed = VITEST
        .replace("it(\"adds two numbers", more)
        .replace("adds nothing", "adds zero");

    assert_eq!(found(&[("src/add.test.ts", VITEST, &changed)]), []);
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

#[test]
fn a_python_test_that_is_skipped_or_weaker_is_named() {
    let skipped = "    def test_no_questions(self):\n        self.skipTest(\"flaky\")\n";
    let skipped = DJANGO.replace("    def test_no_questions(self):\n", skipped);
    let marker = "import Cart\n\npytestmark = pytest.mark.skip(reason=\"flaky\")\n";
    let all_skipped = PYTEST.replace("import Cart\n", marker);

    let found = found(&[
        ("polls/tests.py", DJANGO, &skipped),
        (
            "tests/broken.py",
            "def test_is(): pass\n",
            "def test_is(:\n",
        ),
        ("tests/test_cart.py", PYTEST, &all_skipped),
    ]);

    let of_django = "the test IndexTests::test_no_questions at polls/tests.py:5 is now skipped";
    let of_pytest = "each of 3 tests is now skipped, because of the marker at \
                     tests/test_cart.py:5: test_starts_empty, TestCoupon::test_is_cheaper, \
                     TestCoupon::test_refuses_an_old_one";
    let expected = [
        weakened("polls/tests.py", 5, of_django),
        weakened("tests/test_cart.py", 5, of_pytest),
        not_compared("tests/broken.py", "Python", 1),
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_change_that_weakens_no_python_test_has_no_signal() {
    let more = "def test_adds():\n    assert Cart([1]).total() == 1\n\n\ndef test_is_empty_first";
    let changed = PYTEST.replace("def test_starts_empty", more);

    assert_eq!(found(&[("tests/test_cart.py", PYTEST, &changed)]), []);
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

#[test]
fn a_ruby_test_that_is_pending_focused_or_weaker_is_named() {
    let pending = RSPEC
        .replace("starts empty\" do\n", "starts empty\" do\n    pending\n")
        .replace("it \"is cheaper", "fit \"is cheaper");
    let weaker = RAILS.replace("    assert_not orders(:paid).pay!\n", "");

    let found = found(&[
        ("spec/broken_spec.rb", "it(\"is\") { }\n", "it(\"is\" { }\n"),
        ("spec/models/cart_spec.rb", RSPEC, &pending),
        ("test/models/order_test.rb", RAILS, &weaker),
    ]);

    let rspec_skipped =
        "the test \"Cart::starts empty\" at spec/models/cart_spec.rb:4 is now skipped";
    let rails_weaker = "the test \"OrderTest::is paid once\" at test/models/order_test.rb:4 has 1 \
                    assertion instead of 2";
    let only = "only focused tests run, because \"Cart::is cheaper with a coupon\" at \
                spec/models/cart_spec.rb:9 is focused";
    let expected = [
        weakened("spec/models/cart_spec.rb", 4, rspec_skipped),
        weakened("test/models/order_test.rb", 4, rails_weaker),
        focused("spec/models/cart_spec.rb", 9, only),
        not_compared("spec/broken_spec.rb", "Ruby", 1),
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_change_that_weakens_no_ruby_test_has_no_signal() {
    let more = "it(\"adds\") { expect(Cart.new([1]).total).to eq(1) }\n\n  it \"is empty first\"";
    let changed = RSPEC.replace("it \"starts empty\"", more);
    let renamed = RAILS.replace("is paid once", "cannot be paid twice");

    let found = found(&[
        ("spec/models/cart_spec.rb", RSPEC, &changed),
        ("test/models/order_test.rb", RAILS, &renamed),
    ]);

    assert_eq!(found, []);
}
