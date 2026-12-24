//! What holds for the tests of every language. The language here has the grammar of Go, and
//! groups of tests with names, which Go does not have.

use nook_test_reader::{Language, Place, Role, Scope, Test, Tests};
use tree_sitter::Node;

/// The most bytes that the names, the code, and the conditions of a file may take.
const MAX_TEXT: usize = 16 * 1024 * 1024;

static CALLS: Language = Language {
    name: "Calls",
    is_test_file: |_| true,
    grammar: tree_sitter_go::LANGUAGE,
    role,
    condition,
};

/// `group(NAME, ...)`, `test(NAME, ...)`, both also with `focused_`, `skipped_`, or `slow_`
/// before it, `skip()`, and `check()`.
fn role<'t>(place: &Place<'_, 't>) -> Role<'t> {
    let node = place.path[place.path.len() - 1];
    if node.kind() != "call_expression" {
        return Role::Other;
    }
    let function = &place.source[node.child(0).expect("a function").byte_range()];
    let arguments = node.child(1).expect("arguments");
    let name = arguments.named_child(0);
    let mut cursor = arguments.walk();
    let rest = arguments.named_children(&mut cursor).skip(1);
    let scope = Scope {
        name: name
            .map_or("", |name| &place.source[name.byte_range()])
            .into(),
        body: rest.collect(),
        is_focused: function.starts_with("focused_"),
        is_skipped: function.starts_with("skipped_"),
        conditions: Vec::from_iter(function.starts_with("slow_").then(|| "slow".to_owned())),
    };
    match function.rsplit('_').next() {
        Some("group") => Role::Group(scope),
        Some("test") => Role::Test(scope),
        Some("skip") => Role::Skip,
        Some("check") => Role::Assertion,
        _ => Role::Other,
    }
}

fn condition(outer: Node<'_>, _: Node<'_>, _: &str) -> Option<String> {
    (outer.kind() == "if_statement").then(|| "an if".to_owned())
}

/// The tests in a file whose fourth line is the first one of `calls`.
#[track_caller]
fn found(calls: &str) -> Vec<Test> {
    let source = format!("package a\n\nfunc f() {{\n{calls}\n}}\n");
    CALLS.tests_in(&source).expect(calls).all
}

#[test]
fn a_test_is_named_after_the_groups_that_it_is_in() {
    let found = found(
        "group(sum, func() {
            group(two, func() { test(adds) })
            test(is_more)
        })
        test(alone)
        group(empty)",
    );
    let found: Vec<_> = { found.iter() }
        .map(|test| (&*test.name, test.short_name(), test.line))
        .collect();
    let expected = [
        ("sum::two::adds", "adds", 5),
        ("sum::is_more", "is_more", 6),
        ("alone", "alone", 8),
    ];
    assert_eq!(found, expected);
}

#[test]
fn what_a_group_says_is_about_every_test_in_it_and_no_other() {
    let found = found(
        "test(before)
        skipped_group(g, func() { test(a); skipped_test(b) })
        slow_group(h, func() { test(c); slow_test(d); if x { skip() }; test(e) })
        group(i, func() { test(f); skip() })
        skipped_test(k)
        test(after)",
    );
    let found: Vec<_> = { found.iter() }
        .map(|test| (&*test.name, test.is_ignored, test.conditions.join(", ")))
        .collect();
    let of_h = "skipped in an if (1), slow (1)";
    let expected = [
        ("before", false, String::new()),
        ("g::a", true, String::new()),
        ("g::b", true, String::new()),
        ("h::c", false, of_h.to_owned()),
        ("h::d", false, format!("slow (1), {of_h}")),
        ("h::e", false, of_h.to_owned()),
        ("i::f", true, String::new()),
        ("k", true, String::new()),
        ("after", false, String::new()),
    ];
    assert_eq!(found, expected);
}

#[test]
fn only_an_assertion_in_a_test_counts() {
    let found = found(
        "check()
        group(g, func() { check(); test(a, func() { check(); check() }); check(); test(b) })
        check()",
    );
    let found: Vec<_> = found.iter().map(|test| test.assertions).collect();
    assert_eq!(found, [2, 0]);
}

#[test]
fn the_code_of_a_test_is_all_that_its_language_names() {
    let found = found("test(a, 1, /* Why. */ f(2))");
    assert_eq!(
        found[0].code.split_whitespace().collect::<String>(),
        "1f(2)"
    );
}

#[test]
fn code_that_is_nested_as_deep_as_allowed_is_read() {
    // Besides the parentheses: the file, the declaration, its only part, the list of the
    // values, and the number.
    let nested = |depth: usize| {
        let depth = depth - 5;
        let source = format!(
            "package a\nvar x = {}1{}",
            "(".repeat(depth),
            ")".repeat(depth)
        );
        CALLS.tests_in(&source)
    };
    assert_eq!(nested(1024), Ok(Tests::default()));
    assert_eq!(
        nested(1025),
        Err("its code is nested too deeply".to_owned())
    );
}

#[test]
fn a_file_with_so_many_errors_that_the_parser_is_stopped_says_on_which_line() {
    let good = "var x = 1\n".repeat(999);
    let errors = ")".repeat(5000);
    let source = format!("package a\n{good}{errors}\n");
    assert_eq!(
        CALLS.tests_in(&source),
        Err("it is not valid Calls near line 1001".to_owned())
    );
}

#[test]
fn text_of_as_many_bytes_as_allowed_is_read() {
    let too_much = || Err("its tests take too much memory".to_owned());
    let read = |calls: &str| {
        let source = format!("package a\nvar x = {calls}");
        CALLS.tests_in(&source).map(|tests| tests.all.len())
    };
    // The name `a` and the quotes take three bytes.
    let code = |size: usize| format!("test(a, \"{}\")", "x".repeat(size - 3));
    assert_eq!(read(&code(MAX_TEXT)), Ok(1));
    assert_eq!(read(&code(MAX_TEXT + 1)), too_much());

    // What is around the tests counts for each of them again.
    let long = "x".repeat(100_000);
    let group = |tests: usize| {
        let tests = "test(a)\n".repeat(tests);
        format!("group({long}, func() {{\n{tests}}})")
    };
    assert_eq!(read(&group(100)), Ok(100));
    assert_eq!(read(&group(200)), too_much());
    let nested = "test(a, func() {\n".repeat(200) + &long + &"})\n".repeat(200);
    assert_eq!(read(nested.trim_end()), too_much());
    let focused = nested.replace("test", "focused_group");
    assert_eq!(read(focused.trim_end()), too_much());
}
