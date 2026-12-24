//! What is found in the test files of Go that use Ginkgo and Gomega.

use nook_test_reader::{Test, Tests, language_of};

/// What is in a file of the package `a` with `code` on its second line.
#[track_caller]
fn read(code: &str) -> Tests {
    let language = language_of("a_test.go").expect("Go is known");
    language
        .tests_in(&format!("package a\n{code}"))
        .expect(code)
}

/// The names of the tests in a file with `code`.
#[track_caller]
fn names(code: &str) -> Vec<String> {
    let tests = read(code).all.into_iter();
    tests.map(|test| test.name).collect()
}

/// The first test in a file with only `spec`.
#[track_caller]
fn spec(spec: &str) -> Test {
    let mut tests = read(&format!("var _ = {spec}")).all;
    assert!(!tests.is_empty(), "{spec}");
    tests.remove(0)
}

/// The names of what is focused in a file with only `spec`.
#[track_caller]
fn focused(spec: &str) -> Vec<String> {
    let focused = read(&format!("var _ = {spec}")).focused.into_iter();
    focused.map(|focus| focus.name).collect()
}

#[test]
fn a_test_is_named_after_what_it_is_in() {
    let code = r#"
var _ = Describe("Cart", func() {
	Context("with a coupon", Ordered, func() {
		It("is cheaper", func() {})
		When(`it has
			expired`, func() { Specify("is not", func() {}) })
	})
	for _, n := range sizes {
		It(fmt.Sprintf("holds %d",
			n), func() {})
	}
	BeforeEach(func() {})
})

func behaves() { ginkgo.Describe("Shared", func() { ginkgo.It("works", func() {}) }) }

var _ = other.It("is not of Ginkgo", func() {})
var _ = It()
"#;
    let expected = [
        "Cart::with a coupon::is cheaper",
        "Cart::with a coupon::it has expired::is not",
        "Cart::fmt.Sprintf(\"holds %d\", n)",
        "Shared::works",
    ];
    assert_eq!(names(code), expected);
}

#[test]
fn a_table_and_each_of_its_entries_are_tests() {
    let code = r#"
var _ = DescribeTable("adds", func(a, b int) { Expect(a).To(Equal(b)) },
	Entry("one", 1, 1),
	// Why.
	ginkgo.Entry("two", 2, 2),
)
var _ = DescribeTableSubtree("all", func(a int) { It("is", func() {}) }, Entry("three", 3))
"#;
    let tests = read(code).all;
    let found: Vec<_> = { tests.iter() }
        .map(|test| (&*test.name, test.line, test.assertions))
        .collect();
    let expected = [
        ("adds", 3, 1),
        ("adds::one", 4, 0),
        ("adds::two", 6, 0),
        ("all::is", 8, 0),
        ("all::three", 8, 0),
    ];
    assert_eq!(found, expected);
    // Fewer entries do not make it another table.
    let code = "{ Expect ( a ) . To ( Equal ( b ) ) }";
    assert!(
        tests[0].code.trim_end().ends_with(code),
        "{}",
        tests[0].code
    );
    assert_eq!(tests[1].code.replace(' ', ""), "11");
}

#[test]
fn a_test_is_skipped_by_its_name_an_argument_or_a_call() {
    for skipped in [
        "PIt(\"a\", func() {})",
        "XIt(\"a\", func() {})",
        "ginkgo.PIt(\"a\", func() {})",
        "XSpecify(\"a\", func() {})",
        "It(\"a\", Pending, func() {})",
        "It(\"a\", Label(\"b\"), ginkgo.Pending, func() {})",
        "It(\"a\", func() { Skip(\"b\") })",
        "It(\"a\", func() { ginkgo.Skip(\"b\") })",
        "It(\"a\", func() { By(\"b\", func() { Skip(\"c\") }) })",
        "PDescribe(\"a\", func() { It(\"b\", func() {}) })",
        "XContext(\"a\", func() { It(\"b\", func() {}) })",
        "PWhen(\"a\", func() { It(\"b\", func() {}) })",
        "Describe(\"a\", Pending, func() { It(\"b\", func() {}) })",
        "Describe(\"a\", func() { It(\"b\", func() {}); BeforeEach(func() { Skip(\"c\") }) })",
        "Describe(\"a\", func() { JustBeforeEach(func() { Skip(\"c\") }); It(\"b\", f) })",
        "Describe(\"a\", func() { ginkgo.BeforeAll(func() { ginkgo.Skip(\"c\") }); It(\"b\", f) })",
        "PDescribeTable(\"a\", f, Entry(\"b\"))",
        "DescribeTable(\"a\", func() { Skip(\"c\") }, Entry(\"b\"))",
    ] {
        let test = spec(skipped);
        assert!(test.is_ignored, "{skipped}");
        assert_eq!(test.conditions, [""; 0], "{skipped}");
    }
    for runs in [
        "It(\"a\", func() {})",
        "It(\"Pending\", func() { f(Pending) })",
        "It(\"a\", func() { other.Skip(\"b\") })",
        "It(\"a\", func() { /* Skip() */ })",
        "FIt(\"a\", func() {})",
    ] {
        assert!(!spec(runs).is_ignored, "{runs}");
    }
    let entries = read("var _ = DescribeTable(\"a\", f, Entry(\"b\"), XEntry(\"c\"))").all;
    let skipped: Vec<_> = entries.iter().map(|test| test.is_ignored).collect();
    assert_eq!(skipped, [false, false, true]);
}

#[test]
fn what_decides_about_a_skip_is_a_condition() {
    for (spec_with_a_skip, condition) in [
        (
            "It(\"a\", func() { if b { Skip(\"c\") } })",
            "skipped in if b  (1)",
        ),
        (
            "Describe(\"a\", func() { BeforeEach(func() { if b { Skip(\"c\") } }); It(\"d\", f) })",
            "skipped in if b  (1)",
        ),
        (
            "Describe(\"a\", func() { AfterEach(func() { Skip(\"c\") }); It(\"d\", f) })",
            "skipped in AfterEach  (1)",
        ),
    ] {
        let test = spec(spec_with_a_skip);
        assert_eq!(test.conditions, [condition], "{spec_with_a_skip}");
        assert!(!test.is_ignored, "{spec_with_a_skip}");
    }
}

#[test]
fn what_is_focused_is_found_with_and_without_a_test_in_it() {
    let group = "(\"a\", func() { It(\"b\", func() {}) })";
    for (spec, names) in [
        ("FIt(\"a\", func() {})", &["a"][..]),
        ("ginkgo.FSpecify(\"a\", func() {})", &["a"]),
        ("It(\"a\", Focus, func() {})", &["a"]),
        ("It(\"a\", Label(\"b\"), ginkgo.Focus, func() {})", &["a"]),
        (&format!("FDescribe{group}"), &["a"]),
        (&format!("FContext{group}"), &["a"]),
        (&format!("FWhen{group}"), &["a"]),
        ("Describe(\"a\", Focus, func() {})", &["a"]),
        ("FDescribe(\"a\", behavesLikeB)", &["a"]),
        ("Describe(\"a\", func() { FIt(\"b\", f) })", &["a::b"]),
        ("FDescribe(\"a\", func() { FIt(\"b\", f) })", &["a", "a::b"]),
        ("FDescribeTable(\"a\", f, Entry(\"b\"))", &["a"]),
        ("FDescribeTableSubtree(\"a\", f, Entry(\"b\"))", &["a"]),
        ("DescribeTable(\"a\", f, FEntry(\"b\"))", &["a::b"]),
        (&format!("Describe{group}"), &[]),
        ("PIt(\"a\", func() {})", &[]),
        ("It(\"Focus\", func() { f(Focus) })", &[]),
        ("other.FIt(\"a\", func() {})", &[]),
        ("Fail(\"a\")", &[]),
    ] {
        assert_eq!(focused(spec), names, "{spec}");
    }
}

#[test]
fn a_focus_has_its_line_and_its_code_without_the_name() {
    let focus = |name: &str| {
        let code = format!("\nvar _ = FDescribe(\"{name}\", func() {{\n\tIt(\"b\", f)\n}})");
        read(&code).focused.remove(0)
    };
    let (one, other) = (focus("a"), focus("c"));
    assert_eq!(one.line, 3);
    assert_eq!(
        one.code.replace(' ', ""),
        "func(){\nIt(\"b\",f)\n}".replace('\n', "")
    );
    assert_eq!(one.code, other.code);
}

#[test]
fn the_assertions_of_gomega_and_ginkgo_are_counted() {
    for (body, count) in [
        (
            "Expect(a).To(b); Expect(a).NotTo(b); Expect(a).ToNot(b); Ω(a).Should(b); \
             Ω(a).ShouldNot(b)",
            5,
        ),
        ("gomega.Expect(a).To(b); g.Expect(a).To(b)", 2),
        ("Eventually(f).WithTimeout(t).Should(b)", 1),
        ("Consistently(f, 1).ShouldNot(b)", 1),
        ("ExpectWithOffset(1, a).To(b)", 1),
        ("EventuallyWithOffset(1, f).Should(b)", 1),
        ("Expect(f()).Error().To(b)", 1),
        (
            "Eventually(func(g Gomega) { g.Expect(a).To(b) }).Should(c)",
            2,
        ),
        ("By(\"b\", func() { Expect(a).To(b) })", 1),
        ("Fail(\"a\"); ginkgo.Fail(\"a\")", 2),
        ("assert.Equal(GinkgoT(), a, b)", 1),
        // These check nothing.
        ("Expect(a); Ω(a); Eventually(f)", 0),
        ("mail.New(a).To(b); a.To(b); To(b); f(a).Should(b)", 0),
        ("// Expect(a).To(b)", 0),
    ] {
        let test = spec(&format!("It(\"a\", func() {{\n{body}\n}})"));
        assert_eq!(test.assertions, count, "{body}");
    }
    let suite = "func TestA(t *testing.T) { RegisterFailHandler(Fail); RunSpecs(t, \"A\") }";
    assert_eq!(read(suite).all[0].assertions, 1);
    // In a group, it is about no test.
    let before = "Describe(\"a\", func() { BeforeEach(func() { Expect(a).To(b) }); It(\"b\", f) })";
    assert_eq!(spec(before).assertions, 0);
}
