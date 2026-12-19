//! The tests in the Rust files that a task changed.
//!
//! Both versions of a file are read from Git, and nothing is run. The tests are
//! found in the tokens of the file and not in its syntax tree, for three
//! reasons. The arguments of a macro such as `proptest!` have tokens but no
//! syntax tree. Syntax that is newer than this program does not matter. And a
//! parser calls itself for nested code, so a file that an agent wrote could
//! exhaust the stack and end the daemon.
//!
//! A test is a function with an attribute whose last part ends in `test`, such
//! as `#[test]` or `#[tokio::test]`. These count as its assertions:
//!
//! - A macro whose name starts with `assert`, `debug_assert`, or `prop_assert`.
//! - `panic!` and `unreachable!`, which fail the test from a branch.
//! - A call of a function or method whose name starts with `assert`.
//!
//! `unwrap`, `expect`, and `?` do not count. Tests use them mostly to prepare
//! something, so tidying up a test would often be a signal.

use proc_macro2::{Delimiter, Group, TokenStream, TokenTree};

use crate::Error;
use crate::event::DiffSummary;
use crate::task_git::TaskGit;

/// The largest file that is read, in bytes.
const MAX_SIZE: usize = 4 * 1024 * 1024;

/// How many brackets may be nested, so that the functions here that call
/// themselves do not exhaust the stack.
const MAX_DEPTH: usize = 128;

const ASSERTION_MACROS: [&str; 3] = ["assert", "debug_assert", "prop_assert"];
const FAILING_MACROS: [&str; 2] = ["panic", "unreachable"];

/// A changed Rust file. The tests of a version are `Err` with the reason if they
/// could not be read, and empty if the file did not exist in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustFile {
    /// The path of the file, relative to the repository root.
    pub path: String,
    /// The tests in the base commit of the task.
    pub before: Result<Vec<RustTest>, String>,
    /// The tests in the recorded commit of the task.
    pub after: Result<Vec<RustTest>, String>,
}

/// A test in one version of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustTest {
    /// Its name after the modules in the file, such as `tests::adds`.
    pub name: String,
    /// The line of its name, from 1.
    pub line: u32,
    /// Whether `cargo test` runs it.
    pub runs: Runs,
    /// Whether it passes only if it panics.
    pub should_panic: bool,
    /// How many assertions it has.
    pub assertions: usize,
    /// Its parameters and body, without comments and line breaks.
    pub code: String,
}

impl RustTest {
    /// The name without the modules.
    #[must_use]
    pub fn short_name(&self) -> &str {
        self.name.rsplit("::").next().unwrap_or(&self.name)
    }
}

/// Whether `cargo test` runs a test, from the least to the most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Runs {
    /// It has `#[ignore]`.
    Never,
    /// It has `#[cfg(...)]`, or `#[cfg_attr(...)]` with `ignore` or the attribute
    /// that makes it a test.
    Conditionally,
    /// Nothing on the test itself keeps it from running.
    Always,
}

/// Reads the tests of every Rust file in `changes`, as they are in the base
/// commit and in `commit`.
///
/// # Errors
///
/// Returns [`Error::Git`] if git cannot list the changed files. A file that
/// cannot be read is not an error here: its [`RustFile`] says so.
pub(crate) fn read(
    git: &TaskGit,
    changes: &DiffSummary,
    commit: &str,
) -> Result<Vec<RustFile>, Error> {
    if !changes.files.iter().any(|file| is_rust(&file.path)) {
        return Ok(Vec::new());
    }
    let output = git.run(&[
        "diff-tree",
        "-r",
        "-z",
        "--raw",
        "--no-abbrev",
        "--no-renames",
        &changes.base_commit,
        commit,
    ])?;
    let mut fields = output.split_terminator('\0');
    let mut files = Vec::new();
    while let (Some(entry), Some(path)) = (fields.next(), fields.next()) {
        if !is_rust(path) {
            continue;
        }
        let entry: Vec<&str> = entry.trim_start_matches(':').split(' ').collect();
        let &[old_mode, new_mode, old_id, new_id, _] = entry.as_slice() else {
            return Err(Error::Git {
                command: "diff-tree".to_owned(),
                detail: "unexpected output".to_owned(),
            });
        };
        files.push(RustFile {
            path: path.to_owned(),
            before: tests_of(git, old_mode, old_id),
            after: tests_of(git, new_mode, new_id),
        });
    }
    Ok(files)
}

fn is_rust(path: &str) -> bool {
    let extension = path.rsplit_once('.').map(|(_, extension)| extension);
    extension.is_some_and(|extension| extension.eq_ignore_ascii_case("rs"))
}

fn tests_of(git: &TaskGit, mode: &str, id: &str) -> Result<Vec<RustTest>, String> {
    // Anything else is no file, a link, or another repository.
    if !mode.starts_with("100") {
        return Ok(Vec::new());
    }
    let content = git
        .blob(id, MAX_SIZE + 1)
        .map_err(|error| format!("it could not be read: {error}"))?;
    if content.len() > MAX_SIZE {
        return Err(format!("it is larger than {} MiB", MAX_SIZE >> 20));
    }
    let source = str::from_utf8(&content).map_err(|_| "it is not UTF-8".to_owned())?;
    tests_in(source)
}

/// The tests in `source`, in the order of the file, or why they cannot be found.
pub(crate) fn tests_in(source: &str) -> Result<Vec<RustTest>, String> {
    let source = without_shebang(source);
    let tests = match source.parse::<TokenStream>() {
        Ok(tokens) if is_too_deep(&tokens) => Err("its brackets are nested too deeply".to_owned()),
        Ok(tokens) => {
            let mut tests = Vec::new();
            find(tokens, "", &mut tests);
            Ok(tests)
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

/// Adds the tests in `tokens`, which are in `module` of the file, to `tests`.
/// Macros are searched like any other code.
fn find(tokens: TokenStream, module: &str, tests: &mut Vec<RustTest>) {
    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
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
                        read_attribute(group.stream(), false, &mut attributes);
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
                    find(body.stream(), &format!("{module}{name}::"), tests);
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
                let attributes = std::mem::take(&mut attributes);
                let Some(runs) = runs(&attributes) else {
                    continue;
                };
                let rest = &tokens[at + 1..];
                let is_end = |token: &TokenTree| {
                    group(Some(token), Delimiter::Brace).is_some() || is_punct(Some(token), ';')
                };
                let Some(end) = rest.iter().position(is_end) else {
                    continue;
                };
                let code: TokenStream = rest[..=end].iter().cloned().collect();
                let dollar = if variable { "$" } else { "" };
                tests.push(RustTest {
                    name: format!("{module}{dollar}{name}"),
                    line: u32::try_from(name.span().start().line).unwrap_or(u32::MAX),
                    runs,
                    should_panic: attributes.iter().any(|a| a.name == "should_panic"),
                    assertions: assertions(code.clone()),
                    code: code.to_string(),
                });
                next = at + 1 + end + 1;
            }
            TokenTree::Group(group) => {
                find(group.stream(), module, tests);
                if group.delimiter() == Delimiter::Brace {
                    attributes.clear();
                }
            }
            _ => {}
        }
    }
}

struct Attribute {
    /// The last part of its path, such as `test` in `#[tokio::test]`.
    name: String,
    /// Whether it applies only under the condition of a `cfg_attr`.
    is_conditional: bool,
}

/// Adds the attribute with the content `tokens` to `attributes`, and instead of
/// a `cfg_attr` those in it.
fn read_attribute(tokens: TokenStream, is_conditional: bool, attributes: &mut Vec<Attribute>) {
    let mut name = None;
    for token in tokens {
        match token {
            TokenTree::Ident(part) => name = Some(part.to_string()),
            TokenTree::Punct(punct) if punct.as_char() == ':' => {}
            TokenTree::Group(group) if name.as_deref() == Some("cfg_attr") => {
                let tokens: Vec<TokenTree> = group.stream().into_iter().collect();
                let parts = tokens.split(|token| is_punct(Some(token), ','));
                for part in parts.skip(1) {
                    read_attribute(part.iter().cloned().collect(), true, attributes);
                }
                return;
            }
            _ => break,
        }
    }
    attributes.extend(name.map(|name| Attribute {
        name,
        is_conditional,
    }));
}

/// Whether the function with `attributes` runs as a test, or `None` if it is
/// none.
fn runs(attributes: &[Attribute]) -> Option<Runs> {
    let tests = || attributes.iter().filter(|a| a.name.ends_with("test"));
    tests().next()?;
    let mut ignored = attributes.iter().filter(|a| a.name == "ignore").peekable();
    let may_not_run = ignored.peek().is_some()
        || tests().all(|attribute| attribute.is_conditional)
        || attributes.iter().any(|attribute| attribute.name == "cfg");
    Some(if ignored.any(|attribute| !attribute.is_conditional) {
        Runs::Never
    } else if may_not_run {
        Runs::Conditionally
    } else {
        Runs::Always
    })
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
    use super::{Runs, RustTest, tests_in};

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
        for (attributes, runs, should_panic) in [
            ("#[test]", Runs::Always, false),
            (
                "#[should_panic(expected = \"a\")] #[test]",
                Runs::Always,
                true,
            ),
            ("#[test] #[ignore = \"slow\"]", Runs::Never, false),
            (
                "#[cfg_attr(miri, ignore)] #[test]",
                Runs::Conditionally,
                false,
            ),
            (
                "#[cfg_attr(all(a, b), test, ignore)]",
                Runs::Conditionally,
                false,
            ),
            ("#[test] #[cfg(unix)]", Runs::Conditionally, false),
        ] {
            let tests = tests_in(&format!("{attributes} fn a() {{}}")).unwrap();
            let found = (tests[0].runs, tests[0].should_panic);
            assert_eq!(found, (runs, should_panic), "{attributes}");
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
    }
}
