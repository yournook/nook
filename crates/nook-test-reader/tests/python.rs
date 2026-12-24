//! What is found in the test files of Python.

use nook_test_reader::{Marker, Test, language_of};

/// The tests in a file with `code`.
fn read(code: &str) -> Result<Vec<Test>, String> {
    let language = language_of("tests/test_a.py").expect("the language is known");
    language.tests_in(code).map(|tests| tests.all)
}

#[track_caller]
fn names(code: &str) -> Vec<String> {
    let tests = read(code).expect(code).into_iter();
    tests.map(|test| test.name).collect()
}

/// The first test in a file with `code`.
#[track_caller]
fn first(code: &str) -> Test {
    let mut tests = read(code).expect(code);
    assert!(!tests.is_empty(), "{code}");
    tests.remove(0)
}

#[test]
fn files_named_like_tests_and_files_in_directories_for_tests_are_read() {
    for (path, is_read) in [
        ("test_cart.py", true),
        ("src/shop/test_cart.py", true),
        ("src/cart_test.py", true),
        ("shop/tests.py", true),
        ("shop/tests_cart.py", true),
        ("tests/cart.py", true),
        ("shop/tests/unit/cart.py", true),
        ("test/cart.py", true),
        ("cart.py", false),
        ("src/latest.py", false),
        ("src/testing.py", false),
        ("test.py", false),
        ("mytests.py", false),
        ("contests/cart.py", false),
        ("tests/fixtures/test_cart.py", false),
        (".venv/lib/a/tests/test_a.py", false),
        ("tests/data.json", false),
        ("tests/test_a.pyi", false),
        ("tests/test_a", false),
    ] {
        assert_eq!(language_of(path).is_some(), is_read, "{path}");
    }
}

#[test]
fn functions_and_the_methods_of_test_classes_are_tests() {
    let code = r#"
import pytest
from hypothesis import given, strategies as st

def test_adds(): pass

async def test_waits(): pass

@given(st.integers())
def test_holds(number): pass

class TestCart:
    def test_sums(self): pass
    def helper(self): pass
    class TestCoupon:
        def test_is_cheaper(self): pass

class CartTests(unittest.TestCase):
    def testOld(self): pass

@tag("slow")
class Orders(BaseCase, metaclass=Meta):
    if FAST:
        def test_sends(self): pass

class Shared:
    def test_shared(self): pass

class Plain(object, metaclass=Meta):
    def test_plain(self): pass

@pytest.fixture
def test_client(): pass

@pytest.fixture(scope="module")
def test_server(): pass

def make():
    def test_inner(): pass
    class TestInner:
        def test_no(self): pass

check = lambda: [test_no for test_no in []]
def checks_test(): pass
"#;
    let expected = [
        "test_adds",
        "test_waits",
        "test_holds",
        "TestCart::test_sums",
        "TestCart::TestCoupon::test_is_cheaper",
        "CartTests::testOld",
        "Orders::test_sends",
        "Shared::test_shared",
        "Plain::test_plain",
    ];
    assert_eq!(names(code), expected);
    assert_eq!(first(code).line, 5);
}

#[test]
fn a_test_in_a_class_that_is_not_for_tests_runs_only_under_a_condition() {
    let method = "    def test_a(self): assert 1\n";
    for class in [
        "Shared",
        "Shared()",
        "Shared(object)",
        "Shared(metaclass=Meta)",
    ] {
        let shared = first(&format!("class {class}:\n{method}"));
        assert_eq!(shared.conditions, ["taken over by a class (1)"], "{class}");
        assert!(!shared.is_ignored && shared.assertions == 1);
    }
    for class in ["TestA", "TestA(object)", "A(Shared)", "A(Shared, TestCase)"] {
        let test = first(&format!("class {class}:\n{method}"));
        assert_eq!(test.conditions, [""; 0], "{class}");
    }
}

#[test]
fn a_test_is_skipped_by_a_decorator_a_marker_or_a_call() {
    let test = "def test_a(): pass\n";
    let method = "    def test_a(self): pass\n";
    for skipped in [
        format!("@pytest.mark.skip\n{test}"),
        format!("@pytest.mark.skip(reason='slow')\n{test}"),
        format!("@mark.skip('slow')\n{test}"),
        format!("@pytest.mark.xfail\n{test}"),
        format!("@pytest.mark.xfail(reason='slow', strict=True)\n{test}"),
        format!("@pytest.mark.slow\n@pytest.mark.skip # Why.\n{test}"),
        format!("@unittest.skip('slow')\n{test}"),
        format!("@skip('slow')\n{test}"),
        format!("@unittest.expectedFailure\n{test}"),
        format!("@expectedFailure\n{test}"),
        "def test_a(): pytest.skip()".to_owned(),
        "def test_a(): pytest.skip('slow')".to_owned(),
        "def test_a(): skip('slow')".to_owned(),
        "def test_a(): pytest.xfail('slow')".to_owned(),
        "def test_a():\n  with a: pytest.skip()".to_owned(),
        "def test_a():\n  try: a()\n  finally: pytest.skip()".to_owned(),
        "def test_a(): raise SkipTest".to_owned(),
        "def test_a(): raise unittest.SkipTest('slow') from a".to_owned(),
        "class A(TestCase):\n    def test_a(self): self.skipTest('slow')".to_owned(),
        // What is about all tests of a class or a file.
        format!("@pytest.mark.skip\nclass TestA:\n{method}"),
        format!("@unittest.skip('slow')\nclass A(TestCase):\n{method}"),
        format!("class TestA:\n    pytestmark = pytest.mark.skip\n{method}"),
        format!("class TestA:\n{method}    pytestmark = pytest.mark.skip\n"),
        format!("class A(TestCase):\n    def setUp(self): self.skipTest('a')\n{method}"),
        format!(
            "class A(TestCase):\n    @classmethod\n    def setUpClass(cls): raise SkipTest\n{method}"
        ),
        format!("class TestA:\n    def setup_method(self): pytest.skip()\n{method}"),
        format!("def setup_module(): pytest.skip()\n{test}"),
        format!("pytestmark = pytest.mark.skip(reason='slow')\n{test}"),
        format!("pytestmark: list = [pytest.mark.slow, pytest.mark.xfail]\n{test}"),
        format!("pytestmark = (pytest.mark.skip,)\n{test}"),
        format!("pytestmark += [pytest.mark.skip]\n{test}"),
        format!("{test}pytestmark = pytest.mark.skip\n"),
        format!("pytest.skip('slow', allow_module_level=True)\n{test}"),
        format!("raise unittest.SkipTest('slow')\n{test}"),
    ] {
        let test = first(&skipped);
        assert!(test.is_ignored, "{skipped}");
        assert_eq!(test.conditions, [""; 0], "{skipped}");
    }
    for runs in [
        test.to_owned(),
        format!("@pytest.mark.slow\n@tag('skip')\n{test}"),
        format!("@pytest.mark.parametrize('a', [1])\n{test}"),
        format!("pytestmark = pytest.mark.slow\n{test}"),
        format!("pytestmark = [pytest.mark.django_db]\n{test}"),
        format!("pytestmark: list\n{test}"),
        format!("marks = pytest.mark.skip\n{test}"),
        "def test_a(): pytestmark = pytest.mark.skip".to_owned(),
        "def test_a(): raise ValueError('SkipTest')".to_owned(),
        "def test_a():\n  try: a()\n  except E: raise".to_owned(),
        "def test_a(): 'pytest.skip()' # pytest.skip()".to_owned(),
        "def test_a(): query.skip(); pytest.skipped()".to_owned(),
        format!("{test}@pytest.mark.skip\ndef test_b(): pass"),
        format!("{test}@skip('slow')\ndef test_b(): pass"),
        format!("{test}def test_b(): pytest.skip()"),
        format!("{test}@pytest.mark.skip\nclass TestB:\n    def test_b(self): pass"),
        format!("{test}class TestB:\n    pytestmark = pytest.mark.skip"),
        format!("def helper(): pytest.skip()\n{test}"),
        format!("helper = lambda: pytest.skip()\n{test}"),
        format!("@pytest.fixture\ndef test_b(): pytest.skip()\n{test}"),
        format!("class A(TestCase):\n    def tearDown(self): self.skipTest('a')\n{method}"),
    ] {
        let test = first(&runs);
        assert!(!test.is_ignored, "{runs}");
        assert_eq!(test.conditions, [""; 0], "{runs}");
    }
}

/// The first test of `code` has these `conditions` and is not skipped.
fn check_conditions(code: &str, conditions: &[&str]) {
    let test = first(code);
    let mut count = 0;
    let expected: Vec<_> = { conditions.iter().enumerate() }
        .map(|(at, text)| {
            let is_again = at > 0 && conditions[at - 1] == *text;
            count = if is_again { count + 1 } else { 1 };
            format!("{text} ({count})")
        })
        .collect();
    assert_eq!(test.conditions, expected, "{code}");
    assert!(!test.is_ignored, "{code}");
}

#[test]
fn a_marker_with_a_condition_is_a_condition() {
    let test = "def test_a(): pass\n";
    let marked = |mark: &str| format!("@{mark}\n{test}");
    for (code, conditions) in [
        (
            marked("pytest.mark.skipif(a > 1, reason='b')"),
            &["skipif a > 1"][..],
        ),
        (
            marked("pytest.mark.skipif(condition=a, reason='b')"),
            &["skipif a"],
        ),
        (
            marked("pytest.mark.skipif('a\\n', b)"),
            &["skipif ' a\\n ', b"],
        ),
        (marked("pytest.mark.xfail(a, reason='b')"), &["xfail a"]),
        (marked("unittest.skipIf(a, 'b')"), &["skipIf a"]),
        (marked("skipUnless(a, 'b')"), &["skipUnless a"]),
        (
            marked("skipUnlessDBFeature('a', 'b')"),
            &["skipUnlessDBFeature ' a ', ' b '"],
        ),
        (marked("skipIfDBFeature('a')"), &["skipIfDBFeature ' a '"]),
        (
            format!("@pytest.mark.skipif(a)\n@pytest.mark.skipif(a)\n{test}"),
            &["skipif a", "skipif a"],
        ),
        (
            format!("pytestmark = [pytest.mark.skipif(a), pytest.mark.skipif(b)]\n{test}"),
            &["skipif a", "skipif b"],
        ),
        (
            format!("if a:\n  pytestmark = pytest.mark.skip\n{test}"),
            &["skipped in if_statement a"],
        ),
        (
            format!("if a:\n  pytestmark = pytest.mark.skipif(b)\n{test}"),
            &["skipif b in if_statement a"],
        ),
        (
            format!("b = pytest.importorskip('b')\n{test}"),
            &["pytest . importorskip ( ' b ' )"],
        ),
    ] {
        check_conditions(&code, conditions);
    }
}

#[test]
fn what_a_test_or_a_skip_is_in_is_a_condition() {
    let test = "def test_a(): pass\n";
    let body = |body: &str| format!("def test_a():\n  {body}\n");
    for (code, conditions) in [
        (
            body("importorskip('b')"),
            &["importorskip ( ' b ' )"][..],
        ),
        (format!("if a:\n  {test}"), &["if_statement a"]),
        (
            format!("if a:\n  pass\nelse:\n  {test}"),
            &["if_statement a else"],
        ),
        (
            format!("if a:\n  pass\nelif b:\n  {test}"),
            &["elif_clause b", "if_statement a else"],
        ),
        (
            format!("try:\n  import a\nexcept ImportError:\n  {test}"),
            &["except_clause ImportError"],
        ),
        (
            "if a:\n  class TestA:\n    def test_a(self): pass\n".to_owned(),
            &["if_statement a"],
        ),
        (body("if a: pytest.skip()"), &["skipped in if_statement a"]),
        (
            body("pytest.skip() if a else b"),
            &["skipped in if a"],
        ),
        (
            body("b if a else pytest.skip()"),
            &["skipped in if a else"],
        ),
        (body("a or pytest.skip()"), &["skipped in a or"]),
        (body("for a in b: pytest.skip()"), &["skipped in a loop"]),
        (body("while a: pytest.skip()"), &["skipped in a loop"]),
        (
            body("match a:\n    case 1: pytest.skip()"),
            &["skipped in case_clause 1"],
        ),
        (
            body("def b(): pytest.skip()"),
            &["skipped in def b"],
        ),
        (body("b = lambda: pytest.skip()"), &["skipped in lambda"]),
        (
            "class A(TestCase):\n  def setUp(self):\n    if a: self.skipTest('b')\n  def test_a(self): pass"
                .to_owned(),
            &["skipped in if_statement a"],
        ),
    ] {
        check_conditions(&code, conditions);
    }
    for code in [
        format!("for a in b:\n  {test}"),
        format!("try:\n  {test}except A:\n  pass"),
        format!("try:\n  pass\nexcept A:\n  pass\nelse:\n  {test}"),
        format!("with a:\n  {test}"),
        body("pytest.skipped() or a"),
    ] {
        assert_eq!(first(&code).conditions, [""; 0], "{code}");
    }
    let left = first(&body("pytest.skip() or a"));
    assert!(left.is_ignored && left.conditions.is_empty());
    for asked in ["a if pytest.skip() else b", "if pytest.skip(): a"] {
        let asked = first(&body(asked));
        assert!(asked.is_ignored && asked.conditions.is_empty());
    }
}

#[test]
fn a_marker_of_a_file_or_a_class_is_known_with_its_line_and_what_it_adds() {
    let code = "\
import pytest

pytestmark = pytest.mark.skipif(a)

@pytest.mark.usefixtures('b')
@pytest.mark.skip
class TestA:
    pytestmark = [
        pytest.mark.skipif(a),
    ]
    @pytest.mark.skip
    def test_a(self): pass

def test_b(): pass
";
    let marker = |line, conditions: &[&str]| Marker {
        line,
        conditions: conditions.iter().map(ToString::to_string).collect(),
    };
    let of_file = marker(3, &["skipif a (1)"]);
    let tests = read(code).unwrap();
    let markers: Vec<_> = tests.iter().map(|test| &*test.markers).collect();
    let of_class = marker(8, &["skipif a (1)"]);
    assert_eq!(
        markers,
        [
            &[of_class, marker(6, &[]), of_file.clone()][..],
            &[of_file][..]
        ]
    );
}

#[test]
fn assertions_are_counted_wherever_they_are_in_the_test() {
    for (body, count) in [
        ("assert a; assert b == c, 'd'", 2),
        ("for a in b:\n    if a: assert a", 1),
        ("def check(): assert a", 1),
        ("self.assertEqual(a, b); self.assertTrue(a)", 2),
        ("with self.assertRaises(A): b()", 1),
        ("self.fail('a'); pytest.fail('a')", 2),
        ("with pytest.raises(A): b()", 1),
        ("with raises(A), pytest.warns(B): c()", 2),
        ("pytest.deprecated_call(a)", 1),
        (
            "a.b.assert_called_once(); np.testing.assert_allclose(a, b)",
            2,
        ),
        ("assert_frame_equal(a, b)", 1),
        ("a().assertIs(b)", 1),
        // These check nothing.
        ("a.assert_called_once", 0),
        ("a.raises(b); a.fail(); a.warns()", 0),
        ("'assert a' # assert b", 0),
        ("raise AssertionError", 0),
    ] {
        let test = first(&format!("def test_a(self):\n  {body}\n"));
        assert_eq!(test.assertions, count, "{body}");
    }
    let around =
        "assert a\nclass A(TestCase):\n  def setUp(self): assert a\n  def test_a(self): pass";
    assert_eq!(first(around).assertions, 0);
}

#[test]
fn the_code_does_not_depend_on_its_format_the_name_or_the_decorators() {
    let plain = first("def test_a(b): c(1, 'd\\n e')").code;
    let other = "@pytest.mark.parametrize('b', [1, 2])\nasync def test_b( b ):\n    # Why.\n    c(1,\n      'd\\n e')\n";
    assert_eq!(first(other).code, plain);
    for other in [
        "def test_a(c): c(1, 'd\\n e')",
        "def test_a(b): c(2, 'd\\n e')",
        "def test_a(b): c(1, 'f\\n e')",
        "def test_a(b): c(1, 'd\\n f')",
    ] {
        assert_ne!(first(other).code, plain, "{other}");
    }
}

#[test]
fn the_syntax_of_new_versions_is_read() {
    let code = r#"
type Pair[T] = tuple[T, T]

def test_a[T](b: T, /, *, c: int = 1) -> None:
    match b:
        case {"d": [1, *_]} if (e := c) > 1:
            assert f"{e!r:>{c}} {'f'}"
        case _:
            print(f"{{}}", *[1], **{})
    try:
        g()
    except* ValueError as h:
        pass
    async with a as b, c as d:
        await e
"#;
    assert_eq!(first(code).assertions, 1);
}

#[test]
fn a_file_that_cannot_be_read_says_why() {
    let error = read("def test_a():\n    f(\n").unwrap_err();
    assert!(
        error.starts_with("it is not valid Python near line "),
        "{error}"
    );
}

#[test]
fn many_markers_of_many_tests_take_too_much_memory() {
    let code =
        "pytestmark = pytest.mark.skip\n".repeat(2000) + &"def test_a(): pass\n".repeat(2000);
    let error = "its tests take too much memory".to_owned();
    assert_eq!(read(&code), Err(error));
}
