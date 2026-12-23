//! What is found in the test files of Go.

use nook_test_reader::{Test, language_of};

fn tests_in(source: &str) -> Result<Vec<Test>, String> {
    let language = language_of("a_test.go").expect("Go is known");
    language.tests_in(source)
}

/// The tests in a file of the package `a` with `code` on its second line.
#[track_caller]
fn found(code: &str) -> Vec<Test> {
    tests_in(&format!("package a\n{code}")).expect(code)
}

/// The only test in a file with `code`.
#[track_caller]
fn one(code: &str) -> Test {
    let mut tests = found(code);
    assert_eq!(tests.len(), 1, "{code}: {tests:?}");
    tests.remove(0)
}

/// The test of the package `testing` with `body`.
#[track_caller]
fn test(body: &str) -> Test {
    one(&format!("func TestA(t *testing.T) {{\n{body}\n}}"))
}

#[test]
fn only_files_that_the_go_command_tests_are_read() {
    for (path, is_read) in [
        ("a_test.go", true),
        ("internal/b/a_test.go", true),
        ("a.go", false),
        ("a_test.py", false),
        ("_a_test.go", false),
        (".a_test.go", false),
        ("b/_c/a_test.go", false),
        ("b/testdata/a_test.go", false),
        ("b/testdata2/a_test.go", true),
    ] {
        assert_eq!(language_of(path).is_some(), is_read, "{path}");
    }
}

#[test]
fn the_functions_that_the_go_command_runs_are_tests() {
    let source = r#"
import "testing"

func TestAdds(t *testing.T) {}
func Test(t *testing.T) {}
func Test_adds(t *testing.T) {}
func FuzzAdds(f *testing.F) {}
func Testing(t *testing.T) {}
func TestMain(m *testing.M) {}
func TestTwo(t *testing.T, n int) {}
func TestNone() {}
func TestFuzz(f *testing.F) {}
func FuzzTest(t *testing.T) {}
func helper(t *testing.T) {}
func BenchmarkAdds(b *testing.B) {}
func (s *Suite) TestMethod(t *testing.T) {}
"#;
    let found: Vec<_> = { found(source).into_iter() }
        .map(|test| (test.name, test.line))
        .collect();
    let expected = [
        ("TestAdds", 5),
        ("Test", 6),
        ("Test_adds", 7),
        ("FuzzAdds", 8),
    ];
    assert_eq!(found, expected.map(|(name, line)| (name.to_owned(), line)));
}

#[test]
fn an_example_is_a_test_only_if_its_last_comment_says_what_it_prints() {
    for (body, is_test) in [
        ("f()\n// Output:\n// 1", true),
        ("f()\n// output: 1", true),
        ("f()\n//Unordered output:\n// 1", true),
        ("f()\n/* Output: 1 */", true),
        ("f()\n// Why.\n\n// Output: 1", true),
        ("// Output: 1", true),
        ("f()", false),
        ("", false),
        ("f()\n// Prints.\n// Output: 1", false),
        ("// Output: 1\nf()", false),
        ("f()\n// Output: 1\n\n// Why.", false),
        ("f()\n// No output:", false),
    ] {
        let tests = found(&format!("func ExampleAdd() {{\n{body}\n}}"));
        assert_eq!(!tests.is_empty(), is_test, "{body}");
    }
}

#[test]
fn a_test_of_ginkgo_is_named_after_what_it_is_in() {
    let source = r#"
var _ = Describe("Sum", Label("fast"), func() {
	Context(`of "two"`, func() {
		It("adds", func() {})
		ginkgo.Specify("more", func() {})
	})
	It("is" + name + "!", func() {})
	When("empty", func() { DescribeTable("rows", func(n int) {}, Entry("one", 1)) })
})

func shared() {
	DescribeTableSubtree("each", func(n int) { It("holds", func() {}) })
}
"#;
    let found: Vec<_> = { found(source).into_iter() }
        .map(|test| (test.name, test.line, test.is_ignored, test.is_focused))
        .collect();
    let expected = [
        ("Sum::of \"two\"::adds", 5),
        ("Sum::of \"two\"::more", 6),
        ("Sum::\"is\" + name + \"!\"", 8),
        ("Sum::empty::rows", 9),
        ("each::holds", 13),
    ];
    assert_eq!(
        found,
        expected.map(|(name, line)| (name.to_owned(), line, false, false))
    );
}

#[test]
fn a_test_is_skipped_if_nothing_decides_about_the_skip() {
    for body in [
        "t.Skip()",
        "t.Skip(\"slow\")",
        "t.Skipf(\"%d\", 1)",
        "t.SkipNow()",
        "f()\n{ t.Skip() }",
    ] {
        let test = test(body);
        assert!(test.is_ignored, "{body}");
        assert_eq!(test.conditions, [""; 0], "{body}");
    }
    for body in [
        "",
        "s.Skip()",
        "f.Skip()",
        "t.Skipped()",
        "Skipf()",
        "t.Log(\"t.Skip()\")",
        "// t.Skip()",
    ] {
        let test = test(body);
        assert!(!test.is_ignored, "{body}");
        assert_eq!(test.conditions, [""; 0], "{body}");
    }
    let helper = "func helper(t *testing.T) { t.Skip() }\nvar f = func(t *testing.T) { t.Skip() }\n\
                  func (s S) m(t *testing.T) { t.Skip() }\nfunc TestA(t *testing.T) {}";
    assert!(!one(helper).is_ignored);
}

#[test]
fn what_decides_about_a_skip_is_a_condition() {
    for (body, conditions) in [
        (
            "if testing.Short() { t.Skip() }",
            &["testing . Short ( )"][..],
        ),
        ("if n := f(); n > 1 { t.Skip() }", &["n > 1"]),
        ("if a {} else { t.Skip() }", &["not a"]),
        ("if a {} else if b { t.Skip() }", &["not a, b"]),
        ("if a { if b { t.Skip() } }", &["a, b"]),
        ("for range n { t.Skip() }", &["for_statement"]),
        ("switch { case a: t.Skip() }", &["a"]),
        ("switch { default: t.Skip() }", &["default_case"]),
        ("switch x.(type) { case int: t.Skip() }", &["int"]),
        (
            "t.Run(\"a\", func(s *testing.T) { s.Skip() })",
            &["t . Run"],
        ),
    ] {
        let test = test(body);
        let expected = conditions.iter().map(|text| format!("skipped in {text}"));
        let found = test.conditions.iter().map(|condition| {
            let condition = condition.replace(" ,", ",");
            condition
                .strip_suffix(" (1)")
                .expect("numbered")
                .trim_end()
                .to_owned()
        });
        assert_eq!(
            found.collect::<Vec<_>>(),
            expected.collect::<Vec<_>>(),
            "{body}"
        );
        assert!(!test.is_ignored, "{body}");
    }
    let twice = "t.Run(\"a\", func(t *testing.T) { t.Skip() })\n";
    assert_eq!(test(&twice.repeat(2)).conditions.len(), 2);
}

/// Whether the tests `a` and `b` of a group are skipped, and whether they are focused.
fn marks(group: &str) -> [(bool, bool); 2] {
    let found = found(&format!("var _ = {group}"));
    [0, 1].map(|index| (found[index].is_ignored, found[index].is_focused))
}

#[test]
fn a_mark_of_ginkgo_is_about_what_is_in_it() {
    let (plain, skipped, focused) = ((false, false), (true, false), (false, true));
    let two = |group: &str, first: &str, last: &str| {
        marks(&format!(
            "{group}(\"g\", func() {{ {first}; It(\"b\", func() {{}}); {last} }})"
        ))
    };
    let a = "It(\"a\", func() {})";
    assert_eq!(two("Describe", a, ""), [plain, plain]);
    for group in [
        "PDescribe",
        "XDescribe",
        "PContext",
        "XWhen",
        "ginkgo.PDescribe",
    ] {
        assert_eq!(two(group, a, ""), [skipped, skipped], "{group}");
    }
    for group in ["FDescribe", "FContext", "FWhen"] {
        assert_eq!(two(group, a, ""), [focused, focused], "{group}");
    }
    for (first, expected) in [
        ("PIt(\"a\", func() {})", skipped),
        ("XIt(\"a\", func() {})", skipped),
        ("PSpecify(\"a\", func() {})", skipped),
        ("It(\"a\", Pending, func() {})", skipped),
        ("It(\"a\", ginkgo.Pending, func() {})", skipped),
        ("It(\"a\")", skipped),
        ("It(\"a\", func() { Skip(\"slow\") })", skipped),
        ("It(\"a\", func() { ginkgo.Skip(\"slow\") })", skipped),
        ("FIt(\"a\", func() {})", focused),
        ("It(\"a\", Focus, func() {})", focused),
        ("FDescribeTable(\"a\", func() {})", focused),
        ("DescribeTable(\"a\", f, FEntry(\"b\"))", focused),
        ("DescribeTable(\"a\", f, Entry(\"b\"))", plain),
        ("Describe(\"c\", func() { It(\"a\", func() {}) })", plain),
    ] {
        assert_eq!(two("Describe", first, ""), [expected, plain], "{first}");
    }
    for hook in ["BeforeEach", "JustBeforeEach", "BeforeAll"] {
        let hook = format!("{hook}(func() {{ Skip(\"no\") }})");
        assert_eq!(two("Describe", a, &hook), [skipped, skipped], "{hook}");
    }
    let after =
        found("var _ = Describe(\"g\", func() { It(\"a\", f); AfterEach(func() { Skip(\"\") }) })");
    assert_eq!((after[0].is_ignored, after[0].conditions.len()), (false, 1));
}

#[test]
fn a_pending_entry_of_a_table_is_a_condition() {
    for (entry, count) in [("Entry", 0), ("PEntry", 1), ("XEntry", 1)] {
        let table = one(&format!(
            "var _ = DescribeTable(\"a\", f, {entry}(\"b\", 1))"
        ));
        assert_eq!(table.conditions.len(), count, "{entry}");
        assert!(!table.is_ignored, "{entry}");
    }
}

#[test]
fn the_build_constraint_is_a_condition_of_every_test_in_the_file() {
    let test = "package a\nfunc TestA(t *testing.T) {}\nfunc TestB(t *testing.T) {}";
    for (above, conditions) in [
        ("", &[][..]),
        ("//go:build linux\n\n", &["linux (1)"]),
        (
            "// Why.\n\n//go:build linux && !race\n\n",
            &["!race (1)", "linux (1)"],
        ),
        (
            "//go:build linux || (arm && a)\n\n",
            &["linux||(arm&&a) (1)"],
        ),
        ("//go:build (a&&b)\n\n", &["(a&&b) (1)"]),
        ("// go:build linux\n\n", &[]),
    ] {
        for found in tests_in(&format!("{above}{test}")).unwrap() {
            assert_eq!(found.conditions, conditions, "{above}");
        }
    }
    let below = tests_in("package a\n//go:build linux\nfunc TestA(t *testing.T) {}").unwrap();
    assert_eq!(below[0].conditions, [""; 0]);
}

#[test]
fn assertions_are_counted_wherever_they_are_in_the_body() {
    for (body, count) in [
        (
            "t.Error(1); t.Errorf(\"a\"); t.Fatal(1); t.Fatalf(\"a\"); t.Fail(); t.FailNow()",
            6,
        ),
        ("for { if a { t.Error(1) } }", 1),
        ("t.Run(\"a\", func(s *testing.T) { s.Error(1) })", 1),
        ("f(func(tb testing.TB) { tb.Fatal(1) })", 1),
        ("f(func(a, b *testing.T) { b.Fatal(1) })", 1),
        (
            "assert.Equal(t, 1, 2); require.NoError(t, err); assertSame(1); s.requireAll()",
            4,
        ),
        (
            "Expect(a).To(b); Ω(a).Should(b); g.Expect(a).NotTo(b); Eventually(a).Should(b)",
            4,
        ),
        (
            "Consistently(a).Should(b); Fail(\"a\"); RunSpecs(t, \"a\"); ginkgo.Fail(\"a\")",
            4,
        ),
        ("Expect(a); a := assert.New(t); t.Failed(); t.Log(1)", 0),
        (
            "err.Error(); log.Fatal(1); fmt.Errorf(\"a\"); other.Fail()",
            0,
        ),
        ("f(func(t *log.Logger) { t.Fatal(1) })", 0),
        ("f(func(a int, t string) { t.Fatal(1) })", 0),
        ("// t.Error(1)\nx := \"t.Error(1)\"", 0),
    ] {
        assert_eq!(test(body).assertions, count, "{body}");
    }
    let outside =
        "var _ = Describe(\"g\", func() { It(\"a\", f); BeforeEach(func() { Expect(1).To(b) }) })";
    assert_eq!(one(outside).assertions, 0);
}

#[test]
fn the_code_does_not_depend_on_its_format_and_not_on_the_name() {
    let code = |source: &str| one(source).code;
    let plain = code("func TestA(t *testing.T) { f(1, \"a b\") }");
    assert_eq!(plain.trim_end(), "{ f ( 1 , \" a b \" ) }");
    assert_eq!(
        code("func TestB(t *testing.T) {\n\t// Why.\n\tf(1,  \"a b\")\n}"),
        plain
    );
    assert_ne!(code("func TestA(t *testing.T) { f(2, \"a b\") }"), plain);

    let of_ginkgo = code("var _ = It(\"a\", func() { f(1) })");
    assert_eq!(code("var _ = PIt(\"b\", func() {\n\tf(1)\n})"), of_ginkgo);
    assert_ne!(code("var _ = It(\"a\", func() { f(2) })"), of_ginkgo);
}

#[test]
fn a_file_that_cannot_be_read_says_why() {
    let error = |source: &str| tests_in(source).unwrap_err();
    assert_eq!(
        error("package a\n\nfunc TestA(t *testing.T) {\n\tf(\n}\n"),
        "it is not valid Go near line 4"
    );
    assert_eq!(error("package a\n)\n"), "it is not valid Go near line 2");

    // Long enough that the parser is stopped at the error, and deep enough to exhaust the
    // stack of a function that calls itself.
    let deep = format!("package a\n\nvar x = {}", "(".repeat(20_000));
    assert_eq!(error(&deep), "it is not valid Go near line 3");
    let good = "func f() { g(1) }\n".repeat(999);
    let line = error(&format!("package a\n{good}func f() {{ g(] }}\n{good}"));
    let line = line.strip_prefix("it is not valid Go near line ").unwrap();
    assert!((1001..1010).contains(&line.parse().unwrap()), "{line}");

    let nested = |depth: usize| {
        let blocks = "{".repeat(depth) + &"}".repeat(depth);
        format!("package a\nfunc f() {{ {blocks} }}")
    };
    assert_eq!(tests_in(&nested(100)), Ok(Vec::new()));
    assert_eq!(error(&nested(2000)), "its code is nested too deeply");

    // Names, code, and conditions that are copied to every test around them.
    let long = "a".repeat(100_000);
    let tests = "It(\"b\", f)\n".repeat(200);
    for file in [
        format!("package a\nvar _ = Describe(\"{long}\", func() {{\n{tests}\n}})"),
        format!("//go:build {long}\n\npackage a\nvar _ = Describe(\"a\", func() {{\n{tests}\n}})"),
    ] {
        assert_eq!(error(&file), "its tests take too much memory");
    }
    let code = |length| format!("var _ = It(\"a\", \"{}\")", "a".repeat(length));
    assert_eq!(found(&code(1000)).len(), 1);
    let nested = "It(\"a\", func() {\n".repeat(200) + &long + &"})\n".repeat(200);
    assert_eq!(
        error(&format!("package a\nvar _ = {}", nested.trim_end())),
        "its tests take too much memory"
    );
}
