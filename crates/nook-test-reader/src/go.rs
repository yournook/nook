//! The tests of Go: the functions that use the package `testing`, and those of Ginkgo.
//!
//! In Ginkgo, `It` is a test and `Describe` a group. A table is a test, because its function
//! has the assertions, and each `Entry` is one in it. An `F` before the name of any of these
//! focuses it, and a `P` or an `X` skips it. `Focus` and `Pending` as an argument do the
//! same. Ginkgo is known by the names of its functions, alone or after `ginkgo.`.
//!
//! These count as assertions:
//!
//! - `Error`, `Fatal`, `Fail`, and their variants such as `Errorf`, of a parameter whose
//!   type is from `testing`.
//! - Every function of `assert` and `require`, as testify has them.
//! - A function whose name starts with `assert` or `require`.
//! - What Gomega compares, such as `Expect(a).To(Equal(b))`. `Expect(a)` alone checks
//!   nothing.
//! - `Fail` of Ginkgo, and `RunSpecs`, without which none of its tests run.

use tree_sitter::Node;

use crate::walk::{Language, Place, Role, Scope, text};

pub(crate) static GO: Language = Language {
    name: "Go",
    is_test_file,
    grammar: tree_sitter_go::LANGUAGE,
    role,
    condition,
};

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

/// What all has to hold for the `//go:build` line, which is above the package clause.
fn build_constraints(file: Node<'_>, source: &str) -> Vec<String> {
    let mut cursor = file.walk();
    let nodes = file.children(&mut cursor);
    let lines = nodes
        .take_while(|node| node.kind() != "package_clause")
        .filter_map(|node| source[node.byte_range()].strip_prefix("//go:build "));
    let mut all = Vec::new();
    for line in lines {
        let constraint: String = line.split_whitespace().collect();
        // One with `||` or parentheses is not taken apart.
        if constraint.contains(['|', '(']) {
            all.push(constraint);
        } else {
            all.extend(constraint.split("&&").map(str::to_owned));
        }
    }
    all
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
        body: vec![body],
        ..Scope::default()
    };
    is_test.then_some(Role::Test(scope))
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
    // An empty line, which is a second line break, ends a comment.
    let is_one = |a: &Node<'_>, b: &Node<'_>| {
        let between = &source[a.end_byte()..b.start_byte()];
        between.matches('\n').nth(1).is_none()
    };
    let mut comments = comments.unwrap_or_default().chunk_by(is_one);
    let last = comments.next_back().and_then(<[_]>::first);
    last.is_some_and(|comment| {
        let comment = source[comment.byte_range()].to_lowercase();
        let comment = comment.trim_start_matches(['/', '*']).trim_start();
        let comment = comment.strip_prefix("unordered ").unwrap_or(comment);
        comment.starts_with("output:")
    })
}

/// What the call `node` is, or `None` if it does not matter.
fn call<'t>(node: Node<'t>, place: &Place<'_, 't>) -> Option<Role<'t>> {
    let code = |node: Node<'_>| &place.source[node.byte_range()];
    let (operand, name) = called(node, place.source)?;
    let receiver = operand.map(code);
    if matches!(receiver, Some("assert" | "require")) && name != "New"
        || name.starts_with("assert")
        || name.starts_with("require")
    {
        return Some(Role::Assertion);
    }
    if matches!(name, "To" | "ToNot" | "NotTo" | "Should" | "ShouldNot") {
        return is_gomega(operand?, place.source).then_some(Role::Assertion);
    }
    if matches!(receiver, None | Some("ginkgo")) {
        return match name {
            "Skip" => Some(Role::Skip),
            "Fail" | "RunSpecs" => Some(Role::Assertion),
            _ => ginkgo(node, name, place.source),
        };
    }
    let role = match name {
        "Skip" | "Skipf" | "SkipNow" => Role::Skip,
        "Error" | "Errorf" | "Fatal" | "Fatalf" | "Fail" | "FailNow" => Role::Assertion,
        _ => return None,
    };
    is_testing(receiver?, place).then_some(role)
}

/// What is before the last dot of the function that `call` calls, if there is one, and the
/// name after it. `None` if `call` is no call.
fn called<'t, 's>(call: Node<'t>, source: &'s str) -> Option<(Option<Node<'t>>, &'s str)> {
    let function = call.child_by_field_name("function")?;
    let name = function.child_by_field_name("field").unwrap_or(function);
    let operand = function.child_by_field_name("operand");
    Some((operand, &source[name.byte_range()]))
}

/// Whether `actual` is a value that Gomega compares, such as `Expect(a)`, `g.Expect(a)`, or
/// `Eventually(f).WithTimeout(t)`.
fn is_gomega(actual: Node<'_>, source: &str) -> bool {
    let mut next = Some(actual);
    while let Some((operand, name)) = next.and_then(|call| called(call, source)) {
        let name = name.trim_end_matches("WithOffset");
        if matches!(name, "Expect" | "Ω" | "Eventually" | "Consistently") {
            return true;
        }
        next = operand;
    }
    false
}

/// The name of a function of Ginkgo without the letter that focuses or skips.
fn unmarked(name: &str) -> &str {
    name.strip_prefix(['F', 'P', 'X']).unwrap_or(name)
}

/// The test or the group that `call`, which calls `name` of Ginkgo, is, or `None` if it is
/// neither.
fn ginkgo<'t>(call: Node<'t>, name: &str, source: &str) -> Option<Role<'t>> {
    let role = match unmarked(name) {
        "It" | "Specify" | "DescribeTable" | "Entry" => Role::Test,
        "Describe" | "Context" | "When" | "DescribeTableSubtree" => Role::Group,
        _ => return None,
    };
    let arguments = call.child_by_field_name("arguments")?;
    let mut cursor = arguments.walk();
    let arguments = arguments.named_children(&mut cursor);
    let mut arguments = arguments.filter(|argument| !argument.is_extra());
    // On one line, because a person reads it.
    let words = source[arguments.next()?.byte_range()].split_whitespace();
    let text = words.collect::<Vec<_>>().join(" ");
    let mut scope = Scope {
        name: text.trim_matches(['"', '`']).to_owned(),
        is_focused: name.starts_with('F'),
        is_skipped: name.starts_with(['P', 'X']),
        ..Scope::default()
    };
    for argument in arguments {
        let is_entry = called(argument, source).is_some_and(|(_, name)| unmarked(name) == "Entry");
        match source[argument.byte_range()].trim_start_matches("ginkgo.") {
            "Focus" => scope.is_focused = true,
            "Pending" => scope.is_skipped = true,
            // It is a test of its own.
            _ if is_entry => {}
            _ => scope.body.push(argument),
        }
    }
    Some(role(scope))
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

/// The code of `outer` before `inner`, such as `if testing.Short()`, if it decides whether
/// `inner` runs.
fn condition(outer: Node<'_>, inner: Node<'_>, source: &str) -> Option<String> {
    match outer.kind() {
        // What it goes through can be a whole table of cases, which is only data.
        "for_statement" => Some("for".to_owned()),
        // A call decides about the functions that it is given, such as that of a subtest.
        "if_statement" | "expression_case" | "type_case" | "default_case"
        | "communication_case" | "call_expression" => {
            let mut cursor = outer.walk();
            let before = { outer.children(&mut cursor) }.take_while(|node| *node != inner);
            // Before an `else`, what the `if` does otherwise does not matter.
            let deciding = before.filter(|node| node.kind() != "block");
            let code: String = deciding.map(|node| text(node, source)).collect();
            // These always run the function that they are given. A function that is called
            // where it is written, which leaves no code, always runs too.
            let name = code.trim_start_matches("ginkgo . ").trim_end();
            let always = ["", "BeforeEach", "JustBeforeEach", "BeforeAll", "By"];
            (!always.contains(&name)).then_some(code)
        }
        _ => None,
    }
}
