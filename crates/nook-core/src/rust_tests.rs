//! The tests in a Rust file.
//!
//! The tests are found in the tokens of the file and not in its syntax tree, for three
//! reasons. The arguments of a macro such as `proptest!` have tokens but no
//! syntax tree. Syntax that is newer than this program does not matter. And a
//! parser calls itself for nested code, so a file that an agent wrote could
//! exhaust the stack and end the daemon.
//!
//! A test is a function with an attribute whose last part ends in `test`, such
//! as `#[test]`, `#[tokio::test]`, or `#[rstest]`, or with `#[test_case]` or
//! `#[quickcheck]`. Every function in `quickcheck!` is one too. A function is one
//! test, however many such attributes it has, and the [`cases`] that it runs with are
//! in it. These count as its assertions:
//!
//! - A macro whose name starts with `assert`, `debug_assert`, or `prop_assert`.
//! - `panic!` and `unreachable!`, which fail the test from a branch.
//! - A call of a function or method whose name starts with `assert`.
//! - What a function of quickcheck returns, because quickcheck checks it.
//!
//! `unwrap`, `expect`, and `?` do not count. Tests use them mostly to prepare
//! something, so tidying up a test would often be a signal.
//!
//! The conditions of a test are its own and those of everything around it: its
//! modules, a macro, and the file.

mod cases;

use std::borrow::Cow;

pub use nook_test_reader::{Test as RustTest, TestFile as RustFile};
use proc_macro2::{Delimiter, Group, Span, TokenStream, TokenTree};

/// How many brackets may be nested, so that the functions here that call
/// themselves do not exhaust the stack.
const MAX_DEPTH: usize = 128;

/// How many bytes the conditions of all tests of a file may take. Each test has a
/// copy of those around it, so a small file could otherwise fill the memory.
const MAX_CONDITIONS: usize = 16 * 1024 * 1024;

const ASSERTION_MACROS: [&str; 3] = ["assert", "debug_assert", "prop_assert"];
const FAILING_MACROS: [&str; 2] = ["panic", "unreachable"];

pub(crate) fn is_rust(path: &str) -> bool {
    let extension = path.rsplit_once('.').map(|(_, extension)| extension);
    extension.is_some_and(|extension| extension.eq_ignore_ascii_case("rs"))
}

/// The tests in `source`, in the order of the file, or why they cannot be found.
pub(crate) fn tests_in(source: &str) -> Result<Vec<RustTest>, String> {
    let source = without_shebang(source);
    let tests = match source.parse::<TokenStream>() {
        Ok(tokens) if is_too_deep(&tokens) => Err("its brackets are nested too deeply".to_owned()),
        Ok(tokens) => {
            let mut tests = Vec::new();
            let mut left = MAX_CONDITIONS;
            find(tokens, "", &[], false, &mut left, &mut tests).map(|()| tests)
        }
        Err(error) => {
            let line = error.span().start().line;
            Err(format!("it is not valid Rust near line {line}"))
        }
    };
    // The text of every parsed file is kept for its spans until this is called.
    proc_macro2::extra::invalidate_current_thread_spans();
    tests
}

/// Leaves out the text of a first line such as `#!/usr/bin/env cargo`, but not
/// its line break, so that the line numbers stay the same.
fn without_shebang(source: &str) -> &str {
    let source = source.trim_start_matches('\u{feff}');
    match source.strip_prefix("#!") {
        Some(rest) if !rest.trim_start().starts_with('[') => {
            &source[source.find('\n').unwrap_or(source.len())..]
        }
        _ => source,
    }
}

fn is_too_deep(tokens: &TokenStream) -> bool {
    let mut open = vec![tokens.clone().into_iter()];
    while let Some(innermost) = open.last_mut() {
        match innermost.next() {
            Some(TokenTree::Group(_)) if open.len() > MAX_DEPTH => return true,
            Some(TokenTree::Group(group)) => open.push(group.stream().into_iter()),
            Some(_) => {}
            None => drop(open.pop()),
        }
    }
    false
}

/// Adds the tests in `tokens`, which are in `module` of the file and under
/// `conditions`, to `tests`. Macros are searched like any other code. `in_quickcheck` is
/// whether `tokens` are the arguments of `quickcheck!`, which makes a test of every
/// function. `left` is how many bytes the conditions of further tests may take.
fn find(
    tokens: TokenStream,
    module: &str,
    conditions: &[String],
    in_quickcheck: bool,
    left: &mut usize,
    tests: &mut Vec<RustTest>,
) -> Result<(), String> {
    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
    let conditions = both(conditions, &conditions_of(&inner_attributes(&tokens)));
    let mut attributes = Vec::new();
    let mut next = 0;
    while let Some(token) = tokens.get(next) {
        next += 1;
        match token {
            TokenTree::Punct(punct) if punct.as_char() == '#' => {
                let is_inner = is_punct(tokens.get(next), '!');
                let at = next + usize::from(is_inner);
                if let Some(group) = group(tokens.get(at), Delimiter::Bracket) {
                    if !is_inner {
                        read_attribute(group.stream(), None, &mut attributes);
                    }
                    next = at + 1;
                }
            }
            TokenTree::Punct(punct) if matches!(punct.as_char(), ';' | ',') => attributes.clear(),
            TokenTree::Ident(keyword) if keyword == "mod" => {
                if let (Some(TokenTree::Ident(name)), Some(body)) = (
                    tokens.get(next),
                    group(tokens.get(next + 1), Delimiter::Brace),
                ) {
                    let conditions = both(&conditions, &conditions_of(&attributes));
                    let module = format!("{module}{name}::");
                    find(body.stream(), &module, &conditions, false, left, tests)?;
                    attributes.clear();
                    next += 2;
                }
            }
            TokenTree::Ident(keyword) if keyword == "fn" => {
                // `$name` in the definition of a macro.
                let variable = is_punct(tokens.get(next), '$');
                let at = next + usize::from(variable);
                let Some(TokenTree::Ident(name)) = tokens.get(at) else {
                    continue;
                };
                let mut attributes = std::mem::take(&mut attributes);
                if in_quickcheck {
                    attributes.push(Attribute::quickcheck());
                }
                if !attributes.iter().any(Attribute::makes_a_test) {
                    continue;
                }
                let rest = &tokens[at + 1..];
                let is_end = |token: &TokenTree| {
                    group(Some(token), Delimiter::Brace).is_some() || is_punct(Some(token), ';')
                };
                let Some(end) = rest.iter().position(is_end) else {
                    continue;
                };
                if let Some(body) = group(rest.get(end), Delimiter::Brace) {
                    let body: Vec<TokenTree> = body.stream().into_iter().collect();
                    attributes.extend(inner_attributes(&body));
                }
                let signature = &rest[..end];
                let cases = cases::take_cases(&mut attributes, signature);
                let conditions = both(&conditions, &conditions_of_test(&attributes));
                let of_cases = cases.iter().flat_map(|case| &case.conditions);
                let size = |text: &String| size_of::<String>() + text.len();
                *left = left
                    .checked_sub(conditions.iter().chain(of_cases).map(size).sum())
                    .ok_or("its tests have too many conditions")?;
                let is_checked =
                    attributes.iter().any(|a| a.name == "quickcheck") && returns(signature);
                let code: TokenStream = rest[..=end].iter().cloned().collect();
                let dollar = if variable { "$" } else { "" };
                tests.push(RustTest {
                    name: format!("{module}{dollar}{name}"),
                    line: line_of(name.span()),
                    is_ignored: attributes.iter().any(Attribute::ignores),
                    conditions: conditions.into_owned(),
                    markers: Vec::new(),
                    should_panic: attributes.iter().any(|a| a.name == "should_panic"),
                    assertions: assertions(code.clone()) + usize::from(is_checked),
                    code: code.to_string(),
                    cases,
                });
                next = at + 1 + end + 1;
            }
            TokenTree::Group(group) => {
                let conditions = both(&conditions, &conditions_of(&attributes));
                let in_quickcheck = matches!(
                    &tokens[..next - 1],
                    [.., TokenTree::Ident(name), mark]
                        if name == "quickcheck" && is_punct(Some(mark), '!')
                );
                let inside = group.stream();
                find(inside, module, &conditions, in_quickcheck, left, tests)?;
                if group.delimiter() == Delimiter::Brace {
                    attributes.clear();
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// `outer` and `own`. `outer` is not copied for every bracket of a file.
fn both<'a>(outer: &'a [String], own: &[String]) -> Cow<'a, [String]> {
    if own.is_empty() {
        Cow::Borrowed(outer)
    } else {
        Cow::Owned([outer, own].concat())
    }
}

struct Attribute {
    /// The last part of its path, such as `test` in `#[tokio::test]`, but `case` in
    /// `#[case::label]`.
    name: String,
    /// What follows `case` in its path.
    label: Option<String>,
    /// Where its name is.
    span: Span,
    /// What is in the parentheses after its name.
    arguments: TokenStream,
    /// The condition of the `cfg_attr` that it is in.
    condition: Option<String>,
}

impl Attribute {
    /// Stands for what `quickcheck!` does to a function.
    fn quickcheck() -> Self {
        Self {
            name: "quickcheck".to_owned(),
            label: None,
            span: Span::call_site(),
            arguments: TokenStream::new(),
            condition: None,
        }
    }

    fn makes_a_test(&self) -> bool {
        self.name.ends_with("test") || self.name == "quickcheck" || self.makes_a_case()
    }

    /// Whether the function runs once more because of it. test-case has `case` as
    /// another name of `test_case`.
    fn makes_a_case(&self) -> bool {
        matches!(&*self.name, "case" | "test_case" | "test_matrix")
    }

    /// Whether what it belongs to never runs.
    fn ignores(&self) -> bool {
        self.name == "ignore" && self.condition.is_none()
    }
}

/// Adds the attribute with the content `tokens` to `attributes`, and instead of
/// a `cfg_attr` those in it. `condition` is that of the `cfg_attr` around it.
fn read_attribute(tokens: TokenStream, condition: Option<&str>, attributes: &mut Vec<Attribute>) {
    let mut name: Option<String> = None;
    let mut label = None;
    let mut span = Span::call_site();
    let mut arguments = TokenStream::new();
    for token in tokens {
        match token {
            TokenTree::Ident(part) => {
                span = part.span();
                let part = part.to_string().trim_start_matches("r#").to_owned();
                if name.as_deref() == Some("case") {
                    label = Some(part);
                } else {
                    name = Some(part);
                }
            }
            TokenTree::Punct(punct) if punct.as_char() == ':' => {}
            TokenTree::Group(group) if name.as_deref() == Some("cfg_attr") => {
                let mut parts = parts(group.stream()).into_iter();
                let own = parts.next().map_or_else(String::new, |part| text(&part));
                let both = condition.map_or_else(|| own.clone(), |outer| format!("{outer}, {own}"));
                for part in parts {
                    read_attribute(part.into_iter().collect(), Some(&both), attributes);
                }
                return;
            }
            TokenTree::Group(group) => {
                arguments = group.stream();
                break;
            }
            _ => break,
        }
    }
    attributes.extend(name.map(|name| Attribute {
        name,
        label,
        span,
        arguments,
        condition: condition.map(str::to_owned),
    }));
}

/// The attributes such as `#![cfg(unix)]` at the beginning of `tokens`, which
/// belong to what `tokens` are in.
fn inner_attributes(tokens: &[TokenTree]) -> Vec<Attribute> {
    let mut attributes = Vec::new();
    for [hash, mark, content] in tokens.as_chunks::<3>().0 {
        match group(Some(content), Delimiter::Bracket) {
            Some(content) if is_punct(Some(hash), '#') && is_punct(Some(mark), '!') => {
                read_attribute(content.stream(), None, &mut attributes);
            }
            _ => break,
        }
    }
    attributes
}

/// What the `cfg` among `attributes` ask for.
fn conditions_of(attributes: &[Attribute]) -> Vec<String> {
    let mut conditions = Vec::new();
    for attribute in attributes.iter().filter(|a| a.name == "cfg") {
        match &attribute.condition {
            None => add_conditions(attribute.arguments.clone(), &mut conditions),
            Some(condition) => {
                let arguments: Vec<_> = attribute.arguments.clone().into_iter().collect();
                conditions.push(format!("cfg_attr({condition}, cfg({}))", text(&arguments)));
            }
        }
    }
    conditions
}

/// What `attributes`, which are those of a test, ask for.
fn conditions_of_test(attributes: &[Attribute]) -> Vec<String> {
    let mut conditions = conditions_of(attributes);
    conditions.extend(ignored_under(attributes));
    // It is a test if one of these holds, so together they are one condition.
    let test: Option<Vec<&str>> = { attributes.iter() }
        .filter(|a| a.makes_a_test())
        .map(|a| a.condition.as_deref())
        .collect();
    conditions.extend(test.map(|any| format!("cfg_attr({}, test)", any.join(" or "))));
    conditions
}

/// The conditions under which `attributes` ignore what they belong to.
fn ignored_under(attributes: &[Attribute]) -> Vec<String> {
    { attributes.iter().filter(|a| a.name == "ignore") }
        .filter_map(|a| a.condition.as_ref())
        .map(|condition| format!("cfg_attr({condition}, ignore)"))
        .collect()
}

/// Adds each of the conditions `tokens`, which have commas between them and all
/// have to hold.
fn add_conditions(tokens: TokenStream, conditions: &mut Vec<String>) {
    for part in parts(tokens) {
        match part.as_slice() {
            [TokenTree::Ident(name), TokenTree::Group(group)] if name == "all" => {
                add_conditions(group.stream(), conditions);
            }
            [TokenTree::Ident(name)] if name == "test" => {}
            _ => conditions.push(text(&part)),
        }
    }
}

/// The text of a condition. Line breaks, a comma at the end, and the order of what is
/// in `all` or `any` make no difference.
fn text(condition: &[TokenTree]) -> String {
    match condition {
        [TokenTree::Ident(name), TokenTree::Group(group)] => {
            let mut parts: Vec<_> = parts(group.stream())
                .iter()
                .map(|part| text(part))
                .collect();
            parts.sort();
            format!("{name}({})", parts.join(", "))
        }
        _ => code_of(condition),
    }
}

fn code_of(tokens: &[TokenTree]) -> String {
    tokens.iter().cloned().collect::<TokenStream>().to_string()
}

/// The line on which `span` begins, from 1.
fn line_of(span: Span) -> u32 {
    u32::try_from(span.start().line).unwrap_or(u32::MAX)
}

/// Whether a function with `signature` returns something.
fn returns(signature: &[TokenTree]) -> bool {
    let is_arrow = |two: &[TokenTree]| is_punct(two.first(), '-') && is_punct(two.get(1), '>');
    signature.windows(2).any(is_arrow)
}

/// What is between the commas in `tokens`.
fn parts(tokens: TokenStream) -> Vec<Vec<TokenTree>> {
    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
    { tokens.split(|token| is_punct(Some(token), ',')) }
        .filter(|part| !part.is_empty())
        .map(<[TokenTree]>::to_vec)
        .collect()
}

/// How many assertions are in `tokens`.
fn assertions(tokens: TokenStream) -> usize {
    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
    let mut count = 0;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            TokenTree::Group(group) => count += assertions(group.stream()),
            TokenTree::Ident(name) => {
                let name = name.to_string();
                let after = |distance| tokens.get(index + distance);
                let is_macro =
                    is_punct(after(1), '!') && matches!(after(2), Some(TokenTree::Group(_)));
                let is_defined = index.checked_sub(1).is_some_and(
                    |before| matches!(&tokens[before], TokenTree::Ident(word) if word == "fn"),
                );
                // With `::<` for a function with type arguments.
                let is_call = !is_defined
                    && (group(after(1), Delimiter::Parenthesis).is_some()
                        || is_punct(after(1), ':') && is_punct(after(3), '<'));
                let asserts = is_macro
                    && (ASSERTION_MACROS.iter().any(|start| name.starts_with(start))
                        || FAILING_MACROS.contains(&&*name))
                    || is_call && name.starts_with("assert");
                count += usize::from(asserts);
            }
            _ => {}
        }
    }
    count
}

fn is_punct(token: Option<&TokenTree>, wanted: char) -> bool {
    matches!(token, Some(TokenTree::Punct(punct)) if punct.as_char() == wanted)
}

fn group(token: Option<&TokenTree>, delimiter: Delimiter) -> Option<&Group> {
    match token {
        Some(TokenTree::Group(group)) if group.delimiter() == delimiter => Some(group),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{RustTest, tests_in};

    /// The name, the line, and the number of assertions of each test.
    fn found(source: &str) -> Vec<(String, u32, usize)> {
        let tests = tests_in(source).unwrap();
        let summary = |test: RustTest| (test.name, test.line, test.assertions);
        tests.into_iter().map(summary).collect()
    }

    #[test]
    fn tests_are_found_by_their_attribute_in_modules_and_macros() {
        let source = r#"#!/usr/bin/env cargo
//! Docs.
#![allow(dead_code)]
fn not_a_test() { assert!(true); }
#[cfg(test)]
mod tests {
    /// Docs.
    #[test]
    pub(crate) fn adds() -> Result<(), Error> { assert!(a); Ok(()) }
    mod inner {
        #[tokio::test(flavor = "current_thread")]
        #[allow(unused)]
        async fn waits() {}
    }
    proptest! {
        #![proptest_config(x)]
        #[test]
        fn holds(x in 0..9) { prop_assert!(x < 9); prop_assert_eq!(x, x); }
    }
    macro_rules! case {
        ($name:ident) => { #[test] fn $name() { assert!(b); } };
    }
    #[test_log::test]
    fn logs() {}
    #[test]
    const X: u8 = 1;
    fn helper() {}
}
"#;
        let expected = [
            ("tests::adds", 9, 1),
            ("tests::inner::waits", 13, 0),
            ("tests::holds", 18, 2),
            ("tests::$name", 21, 1),
            ("tests::logs", 24, 0),
        ];
        assert_eq!(
            found(source),
            expected.map(|(name, line, count)| (name.to_owned(), line, count))
        );
    }

    #[test]
    fn a_function_of_quickcheck_is_a_test_whose_result_is_an_assertion() {
        let source = r"
#[quickcheck] fn a(x: u8) -> bool { assert!(x); x == x }
#[quickcheck_macros::quickcheck] fn b<T: X>(x: T) { assert!(x); }
#[test] fn c() -> Result<(), Error> { Ok(()) }
quickcheck! {
    fn d(x: u8) -> bool { fn helper() {} x == x }
    #[ignore] #[test] fn e(x: u8) -> TestResult { f(x) }
}
quickcheck::quickcheck! { fn f(x: u8) -> bool { x == x } }
macro_rules! quickcheck { () => { fn g() -> bool { true } } }
other! { fn h(x: u8) -> bool { quickcheck; { fn i() {} } } }
";
        let expected = [
            ("a", 2, 2),
            ("b", 3, 1),
            ("c", 4, 0),
            ("d", 6, 1),
            ("e", 7, 1),
            ("f", 9, 1),
        ];
        assert_eq!(
            found(source),
            expected.map(|(name, line, count)| (name.to_owned(), line, count))
        );
        let tests = tests_in(source).unwrap();
        let ignored: Vec<_> = tests.iter().filter(|t| t.is_ignored).collect();
        assert_eq!(ignored.len(), 1);
        assert_eq!(ignored[0].name, "e");
        assert!(tests.iter().all(|test| test.conditions.is_empty()));
    }

    #[test]
    fn a_function_with_several_attributes_that_make_a_test_is_one_test() {
        for attributes in [
            "#[rstest] #[tokio::test]",
            "#[test] #[quickcheck]",
            "#[test_case(1)] #[test_case(2)] #[tokio::test]",
        ] {
            let source = format!("{attributes} fn a() {{}}");
            assert_eq!(found(&source), [("a".to_owned(), 1, 0)], "{attributes}");
        }
    }

    #[test]
    fn assertions_are_counted_wherever_they_are_in_the_body() {
        for (body, count) in [
            ("assert!(a); assert_eq!(b, c); debug_assert!(d);", 3),
            ("for x in y { if z { insta::assert_snapshot!(x) } }", 1),
            ("check(|| assert_ne!(a, b)); vec![{ assert!(c) }];", 2),
            (
                "let Ok(a) = b else { panic!() }; match c { _ => unreachable!() }",
                2,
            ),
            (
                "fixture.assert_passed(1); assert_found(2); assert_send::<T>();",
                3,
            ),
            ("a.unwrap(); b.expect(\"c\"); d?;", 0),
            (
                "fn assert_it() {} let assert = 1; assert_cmd::run(); assert != 2;",
                0,
            ),
            ("// assert!(a);\n \"assert!(b)\";", 0),
        ] {
            let source = format!("#[test] fn a() {{ {body} }}");
            assert_eq!(found(&source)[0].2, count, "{body}");
        }
    }

    #[test]
    fn the_attributes_say_whether_a_test_runs() {
        for (attributes, is_ignored, conditions, should_panic) in [
            ("#[test]", false, &[][..], false),
            (
                "#[should_panic(expected = \"a\")] #[test]",
                false,
                &[],
                true,
            ),
            ("#[test] #[ignore = \"slow\"]", true, &[], false),
            (
                "#[cfg_attr(miri, ignore)] #[test]",
                false,
                &["cfg_attr(miri, ignore)"],
                false,
            ),
            (
                "#[cfg_attr(all(b, a), test, ignore)]",
                false,
                &["cfg_attr(all(a, b), ignore)", "cfg_attr(all(a, b), test)"],
                false,
            ),
            (
                "#[test] #[cfg(all(test, unix, not(miri),))]",
                false,
                &["unix", "not(miri)"],
                false,
            ),
            (
                "#[cfg_attr(a, cfg_attr(b, cfg(c)))] #[test]",
                false,
                &["cfg_attr(a, b, cfg(c))"],
                false,
            ),
        ] {
            let tests = tests_in(&format!("{attributes} fn a() {{}}")).unwrap();
            let test = &tests[0];
            assert_eq!(test.conditions, conditions, "{attributes}");
            let found = (test.is_ignored, test.should_panic);
            assert_eq!(found, (is_ignored, should_panic), "{attributes}");
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_says_why() {
        assert_eq!(
            tests_in("\nfn a() {\n").unwrap_err(),
            "it is not valid Rust near line 2"
        );
        // Deep enough to exhaust the stack of a function that calls itself.
        let deep = format!("{}{}", "(".repeat(1_000_000), ")".repeat(1_000_000));
        assert_eq!(
            tests_in(&deep).unwrap_err(),
            "its brackets are nested too deeply"
        );
        let long = "a".repeat(1024 * 1024);
        let tests = "#[test] fn a() {}\n".repeat(16);
        assert_eq!(
            tests_in(&format!("#![cfg({long})]\n{tests}")).unwrap_err(),
            "its tests have too many conditions"
        );
    }
}
