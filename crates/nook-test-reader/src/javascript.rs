//! The tests of JavaScript and TypeScript: those of Jest, Vitest, Mocha, Jasmine, the test runner
//! of Node, Playwright Test, and Cypress. All of these use the same names, so nothing looks at what
//! a file imports.
//!
//! A call with an unknown word, such as `test.step`, is no test. A test without a function never
//! runs.
//!
//! The rows of `test.each` are only data. They do not belong to the code of the test, so fewer of
//! them do not make it another one.
//!
//! Alone, `expect(a)` checks nothing. A property that Chai checks when it is read, such as
//! `expect(a).to.be.true`, is an assertion.

use tree_sitter::Node;
use tree_sitter_language::LanguageFn;

use crate::walk::{Language, Place, Role, Scope, code, items, one_line};

// The grammar for TSX also reads JavaScript with and without JSX. In TypeScript without JSX,
// `<T>a` is a cast, which that grammar takes for an element.
pub(crate) static JAVASCRIPT: Language = language(
    "JavaScript",
    |path| is_test_file(path, &["js", "jsx", "mjs", "cjs"]),
    tree_sitter_typescript::LANGUAGE_TSX,
);
pub(crate) static TYPESCRIPT: Language = language(
    "TypeScript",
    |path| is_test_file(path, &["ts", "mts", "cts"]),
    tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
);
pub(crate) static TSX: Language = language(
    "TypeScript",
    |path| is_test_file(path, &["tsx"]),
    tree_sitter_typescript::LANGUAGE_TSX,
);

/// What a test gets as its context, and Chai. Their members have the names of the functions that
/// are also used alone, such as `t.test` and `chai.expect`.
const CONTEXTS: &[&str] = &["t", "ctx", "context", "testInfo", "chai"];

const COMPARED: &[&str] = &["expect", "expectAsync", "expectTypeOf"];

/// The properties with which Chai and its plugins check something without a call.
const CHECKED: &[&str] = &[
    "ok",
    "true",
    "false",
    "null",
    "undefined",
    "NaN",
    "exist",
    "empty",
    "arguments",
    "extensible",
    "sealed",
    "frozen",
    "finite",
    "called",
    "calledOnce",
    "fulfilled",
    "rejected",
];

/// The functions that always run the function that they get, if a test in their group runs.
const ALWAYS: &[&str] = &["before", "beforeAll", "beforeEach", "step"];

const fn language(
    name: &'static str,
    is_test_file: fn(&str) -> bool,
    grammar: LanguageFn,
) -> Language {
    Language {
        name,
        is_test_file,
        grammar,
        role,
        condition,
    }
}

/// What is in `fixtures` is read by tests and can be wrong on purpose.
fn is_test_file(path: &str, extensions: &[&str]) -> bool {
    let (directories, name) = path.rsplit_once('/').unwrap_or(("", path));
    let mut directories = directories.split('/');
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    let is_left_out = |part: &str| matches!(part, "fixtures" | "__fixtures__" | "node_modules");
    extensions.contains(&extension)
        && !directories.clone().any(is_left_out)
        && (matches!(stem, "test" | "spec")
            // The runner of Node, Jasmine, and Bun find files with these names by themselves.
            || stem.starts_with("test-")
            || ["-test", "_test", "-spec", "_spec", "Spec"]
                .iter()
                .any(|end| stem.ends_with(end))
            || stem
                .split('.')
                .skip(1)
                .any(|part| matches!(part, "test" | "spec" | "cy"))
            || directories.any(|part| matches!(part, "__tests__" | "test" | "tests")))
}

fn role<'t>(place: &Place<'_, 't>) -> Role<'t> {
    let &Place { path, source } = place;
    match *path {
        [.., node] if node.kind() == "program" => Role::Group(Scope::default()),
        [.., node] if node.kind() == "call_expression" => call(node, place),
        [.., node] if node.kind() == "member_expression" && is_checked(node, source) => {
            Role::Assertion
        }
        // Not the call itself, so that what it gets can be a condition.
        [.., call, node] if node.kind() == "arguments" && is_skip(call, place) => Role::Skip,
        _ => Role::Other,
    }
}

#[derive(Debug, Default)]
struct Chain<'t, 's> {
    /// Such as `test`, `only`, and `each` in `test.only.each(rows)("adds", f)`. The first one
    /// is empty if it is no name, such as in `[1].map(f)`.
    words: Vec<&'s str>,
    given: Vec<(&'s str, Node<'t>)>,
}

impl<'t, 's> Chain<'t, 's> {
    fn of(node: Node<'t>, source: &'s str) -> Self {
        let mut chain = Self::default();
        let mut next = Some(node);
        let mut arguments = None;
        while let Some(node) = next {
            let name = match node.kind() {
                "call_expression" => {
                    arguments = node.child_by_field_name("arguments");
                    next = node.child_by_field_name("function");
                    continue;
                }
                "member_expression" => {
                    next = node.child_by_field_name("object");
                    node.child_by_field_name("property")
                }
                kind => {
                    next = None;
                    matches!(kind, "identifier" | "this").then_some(node)
                }
            };
            let word = name.map_or("", |name| &source[name.byte_range()]);
            chain.words.push(word);
            chain
                .given
                .extend(arguments.take().map(|given| (word, given)));
        }
        chain.words.reverse();
        if let [context, name, ..] = chain.words[..]
            && CONTEXTS.contains(&context)
            && (is_test(name).is_some() || COMPARED.contains(&name))
        {
            chain.words.remove(0);
        }
        chain
    }

    fn called(call: Node<'t>, source: &'s str) -> Self {
        let function = call.child_by_field_name("function");
        function.map_or_else(Self::default, |function| Self::of(function, source))
    }

    fn first(&self) -> &'s str {
        self.words.first().unwrap_or(&"")
    }

    fn last(&self) -> &'s str {
        self.words.last().unwrap_or(&"")
    }

    fn is_compared(&self) -> bool {
        COMPARED.contains(&self.first()) && !self.given.is_empty()
    }
}

/// `None` if it makes neither a test nor a group. An `f` before the name focuses it, and an `x`
/// skips it.
fn is_test(name: &str) -> Option<bool> {
    match name.strip_prefix(['f', 'x']).unwrap_or(name) {
        "it" | "test" | "specify" => Some(true),
        "describe" | "context" | "suite" => Some(false),
        _ => None,
    }
}

fn is_function(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "arrow_function"
            | "function_expression"
            | "function_declaration"
            | "generator_function"
            | "generator_function_declaration"
            | "method_definition"
    )
}

fn is_text(node: Node<'_>) -> bool {
    matches!(node.kind(), "string" | "template_string")
}

fn arguments(call: Node<'_>) -> Vec<Node<'_>> {
    let arguments = call.child_by_field_name("arguments");
    arguments.map_or_else(Vec::new, items)
}

fn call<'t>(node: Node<'t>, place: &Place<'_, 't>) -> Role<'t> {
    let source = place.source;
    let chain = Chain::called(node, source);
    match declared(node, &chain, source) {
        Some((true, mut scope)) => {
            let around = place.path.array_windows();
            let around = around.filter_map(|&[outer, inner]| decides(outer, inner, source));
            scope.conditions.extend(around);
            Role::Test(scope)
        }
        // What decides about a group is a condition of each test in it already.
        Some((false, scope)) => Role::Group(scope),
        None => assertions(node, &chain, source),
    }
}

/// Also whether it is a test. `None` if `call` makes neither a test nor a group.
fn declared<'t>(call: Node<'t>, chain: &Chain<'t, '_>, source: &str) -> Option<(bool, Scope<'t>)> {
    let first = chain.first();
    let mut is_test = is_test(first)?;
    let mut scope = Scope {
        is_focused: first.starts_with('f'),
        is_skipped: first.starts_with('x'),
        ..Scope::default()
    };
    let mut is_marked = false;
    for word in &chain.words[1..] {
        let given = chain.given.iter().find(|(name, _)| name == word);
        match *word {
            "describe" => is_test = false,
            "only" => scope.is_focused = true,
            "skip" | "todo" | "fixme" => (scope.is_skipped, is_marked) = (true, true),
            // It passes only if it fails.
            "failing" | "fails" | "fail" => {
                scope.conditions.push((*word).to_owned());
                is_marked = true;
            }
            "concurrent" | "sequential" | "serial" | "parallel" => {}
            // Without a second call, it only makes the function that makes the test.
            "each" | "for" => _ = given?,
            "skipIf" | "todoIf" | "runIf" | "if" => {
                let given = given.map(|(_, given)| code(*given, source))?;
                scope.conditions.push(format!("{word} {given}"));
            }
            _ => return None,
        }
    }
    let arguments = arguments(call);
    let (&name, body) = arguments.split_first()?;
    // `test.skip(isSlow, "why")` of Playwright and `context.skip("why")` of Node are about the
    // test that they are in.
    let is_named = is_text(name) && !(is_marked && first == "context");
    let is_declared = is_named || !is_marked && !body.is_empty();
    if !is_declared && !body.iter().any(|node| is_function(*node)) {
        return None;
    }
    let text = &source[name.byte_range()];
    let text = if is_text(name) {
        &text[1..text.len() - 1]
    } else {
        text
    };
    scope.name = one_line(text);
    scope.is_skipped |= is_test && body.is_empty();
    for options in body.iter().filter(|node| node.kind() == "object") {
        for option in items(*options) {
            read_option(option, &mut scope, source);
        }
    }
    scope.body = body.to_vec();
    Some((is_test, scope))
}

/// Such as `skip: true`.
fn read_option(option: Node<'_>, scope: &mut Scope<'_>, source: &str) {
    // `{ skip }` has no key and no value.
    let key = option.child_by_field_name("key").unwrap_or(option);
    let value = option.child_by_field_name("value").unwrap_or(option);
    let is_off = matches!(value.kind(), "false" | "undefined");
    match &source[key.byte_range()] {
        "only" if !is_off => scope.is_focused = true,
        "skip" | "todo" if !is_off => match unless(value, source) {
            Some(condition) => scope.conditions.push(format!("skip {condition}")),
            None => scope.is_skipped = true,
        },
        _ => {}
    }
}

/// What has to be false for no skip to happen. `None` if it always happens, because `value` is true
/// or says why.
fn unless(value: Node<'_>, source: &str) -> Option<String> {
    let is_always = value.kind() == "true" || is_text(value);
    (!is_always).then(|| code(value, source))
}

fn assertions<'t>(call: Node<'_>, chain: &Chain<'_, '_>, source: &str) -> Role<'t> {
    let is_assertion = match chain.words[..] {
        ["expect", "assertions"] | ["t", "plan"] => {
            let count = arguments(call)
                .first()
                .map(|count| &source[count.byte_range()]);
            let count = count.and_then(|count| count.parse().ok());
            return Role::Assertions(count.unwrap_or(1));
        }
        ["expect", "hasAssertions" | "fail" | "unreachable"] => true,
        ["console", ..] => false,
        [name, ..] if COMPARED.contains(&name) => chain.is_compared(),
        _ => {
            let last = chain.last();
            let is_any = |word: &&str| matches!(*word, "assert" | "should");
            chain.words.iter().any(is_any)
                || last.starts_with("assert")
                || last.starts_with("expect")
        }
    };
    if is_assertion {
        Role::Assertion
    } else {
        Role::Other
    }
}

fn is_checked(member: Node<'_>, source: &str) -> bool {
    let chain = Chain::of(member, source);
    CHECKED.contains(&chain.last()) && (chain.is_compared() || chain.words.contains(&"should"))
}

fn is_skip(call: Node<'_>, place: &Place<'_, '_>) -> bool {
    let source = place.source;
    let chain = Chain::called(call, source);
    is_skipping(&chain) && declared(call, &chain, source).is_none() && is_run(place)
}

fn is_skipping(chain: &Chain<'_, '_>) -> bool {
    match chain.words[..] {
        ["skip" | "pending"] | ["test", "info", "skip" | "fixme"] => true,
        [from, "skip" | "todo" | "fixme"] => {
            from == "this" || CONTEXTS.contains(&from) || is_test(from).is_some()
        }
        _ => false,
    }
}

/// Nothing here tells whether a function is called that is neither given to a call nor called where
/// it is written, such as a helper.
fn is_run(place: &Place<'_, '_>) -> bool {
    // The skip itself can be a call of `test`.
    let above = &place.path[..place.path.len() - 2];
    let mut around = above.array_windows().rev().take_while(|[outer, _]| {
        outer.kind() != "call_expression"
            || is_test(Chain::called(*outer, place.source).first()).is_none()
    });
    around.all(|[outer, inner]| {
        !is_function(*inner) || matches!(outer.kind(), "arguments" | "parenthesized_expression")
    })
}

/// See [`Language::condition`].
fn condition(outer: Node<'_>, inner: Node<'_>, source: &str) -> Option<String> {
    match outer.kind() {
        "for_statement" | "for_in_statement" | "while_statement" => Some("a loop".to_owned()),
        "catch_clause" => Some("catch".to_owned()),
        "call_expression" if inner.kind() == "arguments" => {
            let chain = Chain::called(outer, source);
            if is_skipping(&chain) {
                return unless(*items(inner).first()?, source);
            }
            let function = outer.child_by_field_name("function")?;
            (!ALWAYS.contains(&chain.last())).then(|| code(function, source))
        }
        _ => decides(outer, inner, source),
    }
}

fn decides(outer: Node<'_>, inner: Node<'_>, source: &str) -> Option<String> {
    let field = |name| outer.child_by_field_name(name);
    let is = |name| field(name) == Some(inner);
    match outer.kind() {
        "if_statement" | "ternary_expression" if !is("condition") => {
            let condition = code(field("condition")?, source);
            let end = if is("alternative") { " else" } else { "" };
            Some(format!("if {condition}{end}"))
        }
        "binary_expression" if is("right") => {
            let operator = field("operator")?.kind();
            let left = field("left")?;
            let is_deciding = matches!(operator, "&&" | "||" | "??");
            is_deciding.then(|| format!("{} {operator}", code(left, source)))
        }
        "switch_case" => Some(format!("case {}", code(field("value")?, source))),
        "switch_default" => Some("default".to_owned()),
        _ => None,
    }
}
