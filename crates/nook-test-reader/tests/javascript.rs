//! What is found in the test files of JavaScript and TypeScript.

use nook_test_reader::{Test, Tests, language_of};

/// What is in the file `path` with `code`.
fn read_as(path: &str, code: &str) -> Result<Tests, String> {
    let language = language_of(path).expect("the language is known");
    language.tests_in(code)
}

#[track_caller]
fn read(code: &str) -> Tests {
    read_as("a.test.ts", code).expect(code)
}

/// The names of the tests in a file with `code`.
#[track_caller]
fn names(code: &str) -> Vec<String> {
    let tests = read(code).all.into_iter();
    tests.map(|test| test.name).collect()
}

/// The first test in a file with `code`.
#[track_caller]
fn first(code: &str) -> Test {
    let mut tests = read(code).all;
    assert!(!tests.is_empty(), "{code}");
    tests.remove(0)
}

/// The names of what is focused in a file with `code`.
#[track_caller]
fn focused(code: &str) -> Vec<String> {
    let focused = read(code).focused.into_iter();
    focused.map(|focus| focus.name).collect()
}

#[test]
fn files_named_like_tests_and_files_in_directories_for_tests_are_read() {
    for extension in ["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts"] {
        for (path, is_read) in [
            ("a.test", true),
            ("src/a.b.spec", true),
            ("cypress/e2e/a.cy", true),
            ("src/a.test.node", true),
            ("test", true),
            ("src/spec", true),
            ("src/test-a", true),
            ("src/a-test", true),
            ("src/a_test", true),
            ("src/a-spec", true),
            ("src/a_spec", true),
            ("spec/aSpec", true),
            ("src/__tests__/a", true),
            ("test/a", true),
            ("packages/a/tests/b/c", true),
            ("a", false),
            ("src/latest", false),
            ("src/inspec", false),
            ("spec/a", false),
            ("src/test-data/a", false),
            ("test/fixtures/a.test", false),
            ("src/__fixtures__/a.test", false),
            ("node_modules/a/a.test", false),
        ] {
            let path = format!("{path}.{extension}");
            assert_eq!(language_of(&path).is_some(), is_read, "{path}");
        }
    }
    for path in [
        "a.test.json",
        "a.test.py",
        "__tests__/a.snap",
        "test/README",
        "a.test",
    ] {
        assert!(language_of(path).is_none(), "{path}");
    }
}

#[test]
fn a_test_is_named_after_the_groups_that_it_is_in() {
    let code = r#"
import { describe, it } from "vitest";

describe('Cart', () => {
  context("with a coupon", function () {
    it(`is
      cheaper`, () => {});
  });
  for (const size of sizes) {
    test(`holds ${size}`, async () => {});
  }
  it("is " + name, () => {});
  specify(name, check);
  beforeEach(() => {});
});
suite.concurrent("Order", { timeout: 5 }, () => { test.sequential("is sent", () => {}); });
test.describe("Page", () => { test("opens", { tag: "@slow" }, async ({ page }) => {}); });
test.describe.serial("Form", () => {});
test("has steps", async (t) => {
  await t.test("one", () => {});
  await test.step("two", async () => {});
  test.setTimeout(1);
});
other.it("is no test", () => {});
/a/.test("is no test");
it();
test.each([1]);
it(name);
"#;
    let expected = [
        "Cart::with a coupon::is cheaper",
        "Cart::holds ${size}",
        "Cart::\"is \" + name",
        "Cart::name",
        "Order::is sent",
        "Page::opens",
        "has steps",
        "has steps::one",
    ];
    assert_eq!(names(code), expected);
    assert_eq!(read(code).all[1].line, 10);
}

#[test]
fn the_rows_of_a_test_do_not_belong_to_its_code() {
    let table =
        "test.each`\n a | b\n ${1} | ${2}\n`('adds $a', ({ a }) => { expect(a).toBe(1); });";
    let rows = "test.only.each([[1, 2], [3, 4]])('adds %i', ({ a }) => { expect(a).toBe(1); });";
    let vitest = "it.for([1])('adds', ({ a }) => { expect(a).toBe(1); })";
    let plain = "test('adds', ({ a }) => { expect(a).toBe(1); })";
    for code in [table, rows, vitest] {
        let test = first(code);
        assert_eq!(test.assertions, 1, "{code}");
        assert_eq!(test.code, first(plain).code, "{code}");
    }
    let group = "describe.each([1])('%i', () => { it('adds', () => {}) })";
    assert_eq!(names(group), ["%i::adds"]);
}

#[test]
fn a_test_is_skipped_by_its_name_a_word_an_option_or_a_call() {
    for skipped in [
        "it.skip('a', () => {})",
        "test.skip(name, () => {})",
        "xit('a', () => {})",
        "xtest('a', () => {})",
        "xspecify('a', () => {})",
        "it.todo('a')",
        "it('a')",
        "test.fixme('a', async () => {})",
        "test.concurrent.skip.each([1])('a', () => {})",
        "test('a', { skip: true }, () => {})",
        "test('a', { skip: 'slow' }, () => {})",
        "test('a', { timeout: 1, todo: true }, () => {})",
        "xdescribe('a', () => { it('b', () => {}) })",
        "xcontext('a', () => { it('b', () => {}) })",
        "describe.skip('a', () => { it('b', () => {}) })",
        "context.skip('a', () => { it('b', () => {}) })",
        "test.describe.fixme('a', () => { test('b', () => {}) })",
        "describe('a', { skip: true }, () => { it('b', () => {}) })",
        "it('a', function () { this.skip() })",
        "it('a', (t) => { t.skip('slow') })",
        "it('a', (t) => { t.todo() })",
        "it('a', (t) => t.skip(`slow`))",
        "it('a', (ctx) => { ctx.skip() })",
        "it('a', (context) => { context.skip('slow') })",
        "it('a', ({ skip }) => { skip() })",
        "it('a', () => { pending('slow') })",
        "test('a', () => { test.skip() })",
        "test('a', () => { test.fixme(true, 'slow') })",
        "test('a', ({}, testInfo) => { testInfo.skip() })",
        "test('a', () => { test.info().fixme() })",
        "it('a', function () { (() => { this.skip() })() })",
        "function shared() { it('a', (t) => { t.skip() }) }",
        "test('a', () => test.step('b', () => { test.skip() }))",
        "describe('a', () => { it('b', () => {}); beforeEach((t) => { t.skip() }) })",
        "describe('a', () => { before(function () { this.skip() }); it('b', () => {}) })",
        "test.beforeAll(() => { test.skip(true) }); test('b', () => {})",
        "test.skip(); test('b', () => {})",
    ] {
        let test = first(skipped);
        assert!(test.is_ignored, "{skipped}");
        assert_eq!(test.conditions, [""; 0], "{skipped}");
    }
    for runs in [
        "it('a', () => {})",
        "it('a', check)",
        "fit('a', () => {})",
        "test('a', { skip: false }, () => {})",
        "test('a', { todo: undefined, name: true }, () => {})",
        "it('skip', () => { /* t.skip() */ f('t.skip()') })",
        "it('a', () => { query.skip() })",
        "it('a', () => { t.skipped(); page.todo(); it.only() })",
        "it('a', () => { const helper = () => { t.skip() } })",
        "it('a', () => { const helper = () => { rows.forEach(() => { t.skip() }) } })",
        "function helper(t) { t.skip() } it('a', () => {})",
        "const helper = { skips(t) { t.skip() } }; it('a', () => {})",
        "const helper = function (t) { t.skip() }; it('a', () => {})",
        "function* helper(t) { t.skip() } it('a', () => {})",
        "it('a', () => {}); it('b', (t) => { t.skip() })",
        "it('a', () => {}); it.skip('b', () => {})",
        "describe('a', () => { it('b', () => {}); it('c', (t) => { t.skip() }) })",
    ] {
        let test = first(runs);
        assert!(!test.is_ignored, "{runs}");
        assert_eq!(test.conditions, [""; 0], "{runs}");
    }
}

#[test]
fn what_decides_whether_a_test_runs_is_a_condition() {
    for (code, conditions) in [
        ("it.skipIf(a)('b', () => {})", &["skipIf ( a )"][..]),
        ("test.runIf(a > 1)('b', () => {})", &["runIf ( a > 1 )"]),
        ("test.if(a)('b', () => {})", &["if ( a )"]),
        ("test.todoIf(a)('b', () => {})", &["todoIf ( a )"]),
        ("it.failing('b', () => {})", &["failing"]),
        ("it.fails('b', () => {})", &["fails"]),
        ("test.fail('b', () => {})", &["fail"]),
        ("test('b', { skip: a }, () => {})", &["skip a"]),
        ("test('b', { skip }, () => {})", &["skip skip"]),
        (
            "describe.skipIf(a)('b', () => { it('c', () => {}) })",
            &["skipIf ( a )"],
        ),
        ("if (a) { it('b', () => {}) }", &["if ( a )"]),
        ("if (a) it('b', () => {})", &["if ( a )"]),
        ("if (a) {} else { it('b', () => {}) }", &["if ( a ) else"]),
        ("a && it('b', () => {})", &["a &&"]),
        ("it('b', () => {}) && a", &[]),
        ("a || it('b', () => {})", &["a ||"]),
        ("a ?? it('b', () => {})", &["a ??"]),
        ("a ? it('b', () => {}) : c()", &["if a"]),
        ("a ? c() : it('b', () => {})", &["if a else"]),
        ("switch (a) { case 1: it('b', () => {}) }", &["case 1"]),
        ("switch (a) { default: it('b', () => {}) }", &["default"]),
        (
            "if (a) { describe('b', () => { it('c', () => {}) }) }",
            &["if ( a )"],
        ),
        (
            "it('b', (t) => { if (a) { t.skip() } })",
            &["skipped in if ( a )"],
        ),
        ("it('b', (t) => { a && t.skip() })", &["skipped in a &&"]),
        (
            "it('b', (t) => { for (const c of d) { t.skip() } })",
            &["skipped in a loop"],
        ),
        (
            "it('b', (t) => { for (;;) { t.skip() } })",
            &["skipped in a loop"],
        ),
        (
            "it('b', (t) => { while (a) { t.skip() } })",
            &["skipped in a loop"],
        ),
        (
            "it('b', (t) => { try { a() } catch { t.skip() } })",
            &["skipped in catch"],
        ),
        (
            "it('b', (t) => { a.map(() => { t.skip() }) })",
            &["skipped in a . map"],
        ),
        (
            "test('b', () => { test.skip(a === 'c', 'why') })",
            &["skipped in a === ' c '"],
        ),
        (
            "test.skip(({ a }) => a, 'why'); test('b', () => {})",
            &["skipped in ( { a } ) => a"],
        ),
        (
            "describe('b', () => { it('c', () => {}); afterEach((t) => { t.skip() }) })",
            &["skipped in afterEach"],
        ),
    ] {
        let test = first(code);
        let expected: Vec<_> = conditions
            .iter()
            .map(|text| format!("{text} (1)"))
            .collect();
        assert_eq!(test.conditions, expected, "{code}");
        assert!(!test.is_ignored, "{code}");
    }
    for code in [
        "for (const a of b) { it('c', () => {}) }",
        "b.forEach((a) => { it('c', () => {}) })",
        "a + it('b', () => {})",
        "if (it('b', () => {})) {}",
        "it('b', (t) => { if (t.skip) {} })",
    ] {
        assert_eq!(first(code).conditions, [""; 0], "{code}");
    }
}

#[test]
fn what_is_focused_is_found_with_and_without_a_test_in_it() {
    for (code, names) in [
        ("it.only('a', () => {})", &["a"][..]),
        ("fit('a', () => {})", &["a"]),
        ("test.only.each([1])('a', () => {})", &["a"]),
        ("test('a', { only: true }, () => {})", &["a"]),
        ("fdescribe('a', () => { it('b', () => {}) })", &["a"]),
        ("fcontext('a', () => {})", &["a"]),
        ("describe.only('a', shared)", &["a"]),
        ("test.describe.only('a', () => {})", &["a"]),
        ("describe('a', () => { it.only('b', () => {}) })", &["a::b"]),
        ("it('a', () => {})", &[]),
        ("test('a', { only: false }, () => {})", &[]),
        ("xit('a', () => {})", &[]),
        ("it('only', () => { f({ only: true }) })", &[]),
        ("query.only('a', () => {})", &[]),
    ] {
        assert_eq!(focused(code), names, "{code}");
    }
}

#[test]
fn assertions_are_counted_wherever_they_are_in_the_test() {
    for (body, count) in [
        ("expect(a).toBe(b); expect(a).not.toBe(b)", 2),
        ("await expect(a).resolves.toBe(b)", 1),
        ("if (a) { [1].map(() => expect(a).toBe(b)) }", 1),
        ("expect.soft(a).toBe(b); expect.poll(f).toBe(b)", 2),
        ("t.expect(a).toBe(b); ctx.expect(a).toBe(b)", 2),
        ("await expectAsync(a).toBeResolved()", 1),
        ("expectTypeOf(a).toEqualTypeOf<string>()", 1),
        (
            "expect.fail(); expect.unreachable(); expect.hasAssertions()",
            3,
        ),
        ("expect.assertions(3)", 3),
        ("expect.assertions(n)", 1),
        ("t.plan(2)", 2),
        (
            "assert(a); assert.equal(a, b); assert.strict.equal(a, b)",
            3,
        ),
        ("t.assert.equal(a, b); chai.assert.equal(a, b)", 2),
        ("expect(a).to.equal(b); chai.expect(a).to.equal(b)", 2),
        ("expect(a).to.be.true; expect(a).to.not.exist", 2),
        (
            "a.should.equal(b); a.b().should.be.ok; 'a'.should.equal(b)",
            3,
        ),
        ("cy.get('a').should('be.visible').and('be.enabled')", 2),
        ("request(app).get('/').expect(200)", 1),
        ("assertSame(a, b); expectSame(a, b); page.expectOpen()", 3),
        // These check nothing.
        ("expect(a); expect(a).toBe; expect.soft(a); t.expect(a)", 0),
        ("expect(a).not; expect.any(Number); expectAsync(a)", 0),
        ("console.assert(a); a.true; a.b.ok; f(a.exist)", 0),
        ("// expect(a).toBe(b)\nf('expect(a).toBe(b)')", 0),
        ("f(); a.b(); t.log(1); plan(2)", 0),
    ] {
        let test = first(&format!("it('a', async () => {{\n{body}\n}})"));
        assert_eq!(test.assertions, count, "{body}");
    }
    // In a group, they are about no test.
    let group = "describe('a', () => { beforeEach(() => { expect(a).toBe(b); expect.assertions(2) }); \
                 it('b', () => {}) })";
    assert_eq!(first(group).assertions, 0);
}

#[test]
fn the_code_does_not_depend_on_its_format_and_not_on_the_name() {
    let plain = first("it('a', () => { f(1, 'b c'); })").code;
    let other = "test.skip(`d`, () => {\n  // Why.\n  f(1,  'b c');\n});";
    assert_eq!(first(other).code, plain);
    for other in ["f(2, 'b c')", "f(1, 'c')", "f(1, `b c`)"] {
        let code = format!("it('a', () => {{ {other}; }})");
        assert_ne!(first(&code).code, plain, "{other}");
    }
}

#[test]
fn typescript_and_jsx_are_read_in_the_files_that_can_have_them() {
    let types =
        "it('a', () => { const b = <string>c; expect(b as unknown).toBe(<T,>(d: T): T => d); })";
    let element =
        "it('a', () => { render(<A b={1}>it's {c} &amp; d</A>); expect(<></>).toBe(e); })";
    let flow = "it('a', async () => { const { b, ...c } = await import('./b'); expect(b?.c ?? 1).toBe(c); })";
    for (paths, code) in [
        (&["a.test.ts", "a.test.mts", "a.test.cts"][..], types),
        (
            &["a.test.js", "a.test.jsx", "a.test.tsx", "a.test.mjs"],
            element,
        ),
        (
            &["a.test.js", "a.test.cjs", "a.test.ts", "a.test.tsx"],
            flow,
        ),
    ] {
        for path in paths {
            let tests = read_as(path, code).expect(path).all;
            assert_eq!(tests.len(), 1, "{path}");
            assert_eq!(tests[0].assertions, 1, "{path}");
        }
    }
}

#[test]
fn a_file_that_cannot_be_read_says_why() {
    let code = "it('a', () => {\n  f(;\n});\n";
    for (path, name) in [
        ("a.test.js", "JavaScript"),
        ("a.test.ts", "TypeScript"),
        ("a.test.tsx", "TypeScript"),
    ] {
        let error = read_as(path, code).unwrap_err();
        assert_eq!(error, format!("it is not valid {name} near line 2"));
    }
}
