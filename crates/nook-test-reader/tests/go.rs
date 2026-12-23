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
fn a_test_is_skipped_if_nothing_decides_about_the_skip() {
    for body in [
        "t.Skip()",
        "t.Skip(\"slow\")",
        "t.Skipf(\"%d\", 1)",
        "t.SkipNow()",
        "f()\n{ t.Skip() }",
        "func() { t.Skip() }()",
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
            &["if testing . Short ( )"][..],
        ),
        (
            "if n := f(); n > 1 { t.Skip() }",
            &["if n := f ( ) ; n > 1"],
        ),
        ("if a { f() } else { t.Skip() }", &["if a else"]),
        ("if a {} else if b { t.Skip() }", &["if a else, if b"]),
        ("if a { if b { t.Skip() } }", &["if a, if b"]),
        ("if f(func() { t.Skip() }) {}", &["if, f"]),
        ("select { case <-a: t.Skip() }", &["case <- a :"]),
        ("for range n { t.Skip() }", &["for"]),
        ("switch { case a: t.Skip() }", &["case a :"]),
        ("switch { default: t.Skip() }", &["default :"]),
        ("switch x.(type) { case int: t.Skip() }", &["case int :"]),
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
        ("a := assert.New(t); t.Failed(); t.Log(1); f()(1)", 0),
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
    let helper = "func helper(t *testing.T) { t.Error(1) }\nfunc TestA(t *testing.T) {}";
    assert_eq!(one(helper).assertions, 0);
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

    // Every test gets a copy of the condition.
    let long = "a".repeat(100_000);
    let tests = "func TestA(t *testing.T) {}\n".repeat(200);
    let file = format!("//go:build {long}\n\npackage a\n{tests}");
    assert_eq!(error(&file), "its tests take too much memory");

    // The same condition for every skip under it.
    let skips = "t.Skip()\n".repeat(200);
    let file = format!("package a\nfunc TestA(t *testing.T) {{ if {long} {{\n{skips}}} }}");
    assert_eq!(error(&file), "its tests take too much memory");
}
