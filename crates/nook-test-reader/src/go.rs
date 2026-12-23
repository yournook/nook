//! The tests of Go: those of the package `testing`, and those of Ginkgo.
//!
//! These count as assertions:
//!
//! - `Error`, `Fatal`, `Fail`, and their variants such as `Errorf`, of a parameter whose
//!   type is from `testing`.
//! - Every function of `assert` and `require`, as testify has them.
//! - `Expect`, `Ω`, `Eventually`, and `Consistently` of Gomega, if a method such as `To` is
//!   called on what they return.
//! - `Fail` of Ginkgo, and `RunSpecs`, without which none of its tests runs.
//! - A function whose name starts with `assert` or `require`.

use tree_sitter::Node;

use crate::walk::{Language, Place, Role, Scope, text};

pub(crate) static GO: Language = Language {
    name: "Go",
    is_test_file,
    grammar: tree_sitter_go::LANGUAGE,
    role,
    condition,
};

const GOMEGA: [&str; 7] = [
    "Expect",
    "ExpectWithOffset",
    "Ω",
    "Eventually",
    "EventuallyWithOffset",
    "Consistently",
    "ConsistentlyWithOffset",
];

/// The go command leaves out `testdata` and what starts with a dot or an underscore.
fn is_test_file(path: &str) -> bool {
    let is_left_out = |part: &str| part == "testdata" || part.starts_with(['.', '_']);
    path.ends_with("_test.go") && !path.split('/').any(is_left_out)
}

fn role<'t>(place: &Place<'_, 't>) -> Role<'t> {
    let &Place { path, source } = place;
    let Some(&node) = path.last() else {
        return Role::Other;
    };
    match node.kind() {
        "source_file" => Role::Group(Scope {
            conditions: build_constraints(node, source),
            ..Scope::default()
        }),
        "function_declaration" => {
            function(node, source).unwrap_or_else(|| Role::Group(Scope::default()))
        }
        // So that a skip in it is not about the whole file.
        "method_declaration" | "var_declaration" => Role::Group(Scope::default()),
        "call_expression" => call(node, place).unwrap_or(Role::Other),
        _ => Role::Other,
    }
}

/// The parts of the `//go:build` line, which is above the package clause.
fn build_constraints(file: Node<'_>, source: &str) -> Vec<String> {
    let mut cursor = file.walk();
    let nodes = file.children(&mut cursor);
    nodes
        .take_while(|node| node.kind() != "package_clause")
        .filter_map(|node| source[node.byte_range()].strip_prefix("//go:build "))
        .flat_map(parts)
        .collect()
}

/// What all has to hold for `constraint`. One with `||` or parentheses is not taken apart.
fn parts(constraint: &str) -> Vec<String> {
    let constraint: String = constraint.split_whitespace().collect();
    if constraint.contains(['|', '(']) {
        vec![constraint]
    } else {
        constraint.split("&&").map(str::to_owned).collect()
    }
}

/// The test that the function `node` is, or `None` if the go command does not run it.
fn function<'t>(node: Node<'t>, source: &str) -> Option<Role<'t>> {
    let name = &source[node.child_by_field_name("name")?.byte_range()];
    let parameters = node.child_by_field_name("parameters")?;
    let body = node.child_by_field_name("body")?;
    let takes = |kind| {
        parameters.named_child_count() == 1
            && testing_type(parameters.named_child(0), source) == Some(kind)
    };
    let is_test = is_named(name, "Test") && takes("T")
        || is_named(name, "Fuzz") && takes("F")
        || is_named(name, "Example") && has_output(body, source);
    let scope = Scope {
        name: name.to_owned(),
        ..Scope::default()
    };
    is_test.then(|| Role::Test(scope, vec![body]))
}

/// Whether the go command sees `start` as the first word of `name`: in `TestAdd` and
/// `Test`, but not in `Testing`.
fn is_named(name: &str, start: &str) -> bool {
    let rest = name.strip_prefix(start);
    rest.is_some_and(|rest| !rest.starts_with(char::is_lowercase))
}

/// `T` if the type of `parameter` is `*testing.T`, `TB` if it is `testing.TB`, and so on.
fn testing_type<'s>(parameter: Option<Node<'_>>, source: &'s str) -> Option<&'s str> {
    let kind = &source[parameter?.child_by_field_name("type")?.byte_range()];
    kind.trim_start_matches('*').strip_prefix("testing.")
}

/// Whether the last comment of `body` says what an example prints. Without it, the example
/// is compiled but does not run.
fn has_output(body: Node<'_>, source: &str) -> bool {
    let mut cursor = body.walk();
    let nodes: Vec<Node<'_>> = body.named_children(&mut cursor).collect();
    let comments = nodes.rsplit(|node| node.kind() != "comment").next();
    // An empty line ends a comment.
    let mut comments = comments
        .unwrap_or_default()
        .chunk_by(|a, b| b.start_position().row - a.end_position().row < 2);
    let last = comments.next_back().and_then(<[_]>::first);
    last.is_some_and(|comment| {
        let comment = source[comment.byte_range()].to_lowercase();
        let comment = comment.trim_start_matches(['/', '*']).trim_start();
        let comment = comment.strip_prefix("unordered ").unwrap_or(comment);
        comment.starts_with("output:")
    })
}

fn call<'t>(node: Node<'t>, place: &Place<'_, 't>) -> Option<Role<'t>> {
    let (receiver, name) = callee(node, place.source)?;
    if matches!(receiver, None | Some("ginkgo"))
        && let Some(role) = ginkgo(node, name, place.source)
    {
        return Some(role);
    }
    let around = place.path.iter().rev().nth(1)?.kind();
    if GOMEGA.contains(&name) && around == "selector_expression"
        || matches!(receiver, Some("assert" | "require")) && name != "New"
        || name.starts_with("assert")
        || name.starts_with("require")
    {
        return Some(Role::Assertion);
    }
    let role = match name {
        "Skip" | "Skipf" | "SkipNow" => Role::Skip,
        "Error" | "Errorf" | "Fatal" | "Fatalf" | "Fail" | "FailNow" => Role::Assertion,
        _ => return None,
    };
    is_testing(receiver?, place).then_some(role)
}

/// What `node` calls: the code before the last dot, if there is one, and the name.
fn callee<'s>(node: Node<'_>, source: &'s str) -> Option<(Option<&'s str>, &'s str)> {
    let function = node.child_by_field_name("function")?;
    let field = |name| {
        let node = function.child_by_field_name(name)?;
        Some(&source[node.byte_range()])
    };
    match function.kind() {
        "identifier" => Some((None, &source[function.byte_range()])),
        "selector_expression" => Some((field("operand"), field("field")?)),
        _ => None,
    }
}

/// What the call `node` of the function `name` of Ginkgo is, or `None` if it does not matter.
fn ginkgo<'t>(node: Node<'t>, name: &str, source: &str) -> Option<Role<'t>> {
    let is_pending = name.starts_with(['P', 'X']);
    let is_group = match name.strip_prefix(['F', 'P', 'X']).unwrap_or(name) {
        "Describe" | "Context" | "When" | "DescribeTableSubtree" => true,
        "It" | "Specify" | "DescribeTable" => false,
        "Entry" if name == "FEntry" => return Some(Role::Focus),
        "Entry" if is_pending => return Some(Role::Condition("a pending entry".to_owned())),
        _ => {
            return match name {
                "Skip" => Some(Role::Skip),
                "Fail" | "RunSpecs" => Some(Role::Assertion),
                _ => None,
            };
        }
    };
    let arguments = node.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    let arguments = arguments.named_children(&mut cursor);
    let mut arguments = arguments.filter(|argument| !argument.is_extra());
    let text_of_test = arguments.next()?;
    let rest: Vec<Node<'t>> = arguments.collect();
    let has = |decorator: &str| {
        let mut texts = rest.iter().map(|node| &source[node.byte_range()]);
        texts.any(|text| text.trim_start_matches("ginkgo.") == decorator)
    };
    let scope = Scope {
        name: name_in(&source[text_of_test.byte_range()]),
        // One without a body is pending.
        is_skipped: is_pending || rest.is_empty() || has("Pending"),
        is_focused: name.starts_with('F') || has("Focus"),
        conditions: Vec::new(),
    };
    Some(if is_group {
        Role::Group(scope)
    } else {
        Role::Test(scope, rest)
    })
}

/// The name in the argument `text`, on one line. Only a string has quotes at both ends.
fn name_in(text: &str) -> String {
    let content = ['"', '`'].iter().find_map(|&quote| {
        let content = text.strip_prefix(quote)?.strip_suffix(quote)?;
        (!content.contains(quote)).then_some(content)
    });
    let words: Vec<&str> = content.unwrap_or(text).split_whitespace().collect();
    words.join(" ")
}

/// Whether `name` is a parameter from the package `testing` at `place`, so that
/// `err.Error()` and `log.Fatal()` are no assertions.
fn is_testing(name: &str, place: &Place<'_, '_>) -> bool {
    let around = place.path.iter().rev();
    let mut parameters = around.filter_map(|node| node.child_by_field_name("parameters"));
    let declared = parameters.find_map(|parameters| {
        let mut cursor = parameters.walk();
        parameters.named_children(&mut cursor).find(|parameter| {
            let mut cursor = parameter.walk();
            let mut names = parameter.children_by_field_name("name", &mut cursor);
            names.any(|node| &place.source[node.byte_range()] == name)
        })
    });
    testing_type(declared, place.source).is_some()
}

fn condition(outer: Node<'_>, inner: Node<'_>, source: &str) -> Option<String> {
    let is = |name| outer.child_by_field_name(name) == Some(inner);
    let field = |name| {
        let node = outer.child_by_field_name(name);
        node.map_or_else(String::new, |node| text(node, source))
    };
    match outer.kind() {
        "if_statement" if is("consequence") => Some(field("condition")),
        "if_statement" if is("alternative") => Some(format!("not {}", field("condition"))),
        "expression_case" | "type_case" => Some(field("value") + &field("type")),
        "for_statement" | "default_case" | "communication_case" => Some(outer.kind().to_owned()),
        // Such as a subtest. What Ginkgo runs before each test is part of the test.
        "call_expression" => match callee(outer, source) {
            Some((_, "BeforeEach" | "JustBeforeEach" | "BeforeAll")) => None,
            _ => Some(field("function")),
        },
        _ => None,
    }
}
