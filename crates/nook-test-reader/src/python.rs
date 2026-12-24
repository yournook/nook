//! The tests of Python: those of pytest and of `unittest`, which Django uses too.
//!
//! A test is a function whose name starts with `test`, as both programs have it, in a file or
//! in a class. A class for tests is named `Test...` or has a base class. Its base can be a
//! class of the project, and nothing here tells whether that is a `TestCase`. The tests of
//! another class run only if a class for tests takes them over, so that is a condition of
//! them. A fixture is no test. Those of Hypothesis are functions with a decorator.
//!
//! What a decorator, `pytestmark`, or a call says about skipping counts for all that it
//! reaches: a call in `setUp` for the tests of the class, and one outside of every function
//! for the file. A test with `xfail` or `expectedFailure` is skipped, because it cannot fail.
//!
//! The decorators do not belong to the code of the test. So fewer cases of `parametrize` do
//! not make it another one, and they are only data, like the table of a test in Go.
//!
//! These count as assertions:
//!
//! - `assert`.
//! - A function whose name starts with `assert`, also after something else, such as
//!   `self.assertEqual` and `mock.assert_called_once`.
//! - `raises`, `warns`, `deprecated_call`, and `fail` of pytest, and `self.fail`.

use tree_sitter::Node;

use crate::walk::{Language, Place, Role, Scope, text};

pub(crate) static PYTHON: Language = Language {
    name: "Python",
    is_test_file,
    grammar: tree_sitter_python::LANGUAGE,
    role,
    condition,
};

/// The functions that run before every test of their class or file, so that a skip in one is
/// about all of these tests.
const SETUPS: &[&str] = &[
    "setUp",
    "asyncSetUp",
    "setUpClass",
    "setUpTestData",
    "setUpModule",
    "setup_method",
    "setup_class",
    "setup_function",
    "setup_module",
];

/// What is in `fixtures` is read by tests and can be wrong on purpose.
fn is_test_file(path: &str) -> bool {
    let (directories, name) = path.rsplit_once('/').unwrap_or(("", path));
    let mut directories = directories.split('/');
    let Some(stem) = name.strip_suffix(".py") else {
        return false;
    };
    let is_left_out = |part: &str| part == "fixtures" || part.starts_with('.');
    !directories.clone().any(is_left_out)
        && (stem == "tests"
            || stem.starts_with("test_")
            // `unittest` and Django find it, but pytest does not.
            || stem.starts_with("tests_")
            || stem.ends_with("_test")
            || directories.any(|part| matches!(part, "test" | "tests")))
}

fn role<'t>(place: &Place<'_, 't>) -> Role<'t> {
    let &Place { path, source } = place;
    let Some((&node, around)) = path.split_last() else {
        return Role::Other;
    };
    let is_in = |kinds: &[&str]| around.iter().any(|node| kinds.contains(&node.kind()));
    match node.kind() {
        "module" => Role::Group(Scope::default()),
        "assert_statement" => Role::Assertion,
        "raise_statement" => {
            let raised = items(node).first().map(|raised| called(*raised, source));
            match raised.as_deref() {
                Some([.., "SkipTest"]) => Role::Marker(Vec::new()),
                _ => Role::Other,
            }
        }
        // One in a decorator is about what the decorator is for.
        "call" if !is_in(&["decorator"]) => call(node, source),
        // What is in a function belongs to it.
        "lambda"
        | "function_definition"
        | "class_definition"
        | "decorated_definition"
        | "decorator"
        | "assignment"
        | "augmented_assignment"
            if !is_in(&["function_definition", "lambda"]) =>
        {
            declaration(node, around, source)
        }
        _ => Role::Other,
    }
}

/// What `node` in `around`, which is in no function, says about the tests of its class or file.
fn declaration<'t>(node: Node<'t>, around: &[Node<'t>], source: &str) -> Role<'t> {
    match node.kind() {
        "lambda" => Role::Group(Scope::default()),
        "function_definition" => function(node, around, source),
        "class_definition" => Role::Group(Scope {
            name: name(node, source).to_owned(),
            ..Scope::default()
        }),
        // So that its decorators are about the tests of the class and no others.
        "decorated_definition" if is_decorated_class(node) => Role::Group(Scope::default()),
        "decorator" if around.last().is_some_and(|node| is_decorated_class(*node)) => {
            marker(items(node), source)
        }
        _ => {
            let field = |name| node.child_by_field_name(name);
            let is_mark = |left: Node<'_>| &source[left.byte_range()] == "pytestmark";
            match field("right").filter(|_| field("left").is_some_and(is_mark)) {
                Some(list) if matches!(list.kind(), "list" | "tuple") => {
                    marker(items(list), source)
                }
                Some(mark) => marker(vec![mark], source),
                None => Role::Other,
            }
        }
    }
}

/// The nodes in `list` without the comments and the punctuation.
fn items(list: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = list.walk();
    let items = list.named_children(&mut cursor);
    items.filter(|item| !item.is_extra()).collect()
}

/// The code of `node`, as [`text`] gives it.
fn code(node: Node<'_>, source: &str) -> String {
    text(node, source).trim_end().to_owned()
}

/// The name of a function or a class.
fn name<'s>(definition: Node<'_>, source: &'s str) -> &'s str {
    let name = definition.child_by_field_name("name");
    name.map_or("", |name| &source[name.byte_range()])
}

/// The names in `node`, or in what it calls if it is a call, such as `pytest`, `mark`, and
/// `skip`. The first one is empty if it is no name.
fn called<'s>(node: Node<'_>, source: &'s str) -> Vec<&'s str> {
    let mut words = Vec::new();
    let mut next = node.child_by_field_name("function").or(Some(node));
    while let Some(node) = next {
        next = node.child_by_field_name("object");
        let name = match node.kind() {
            "attribute" => node.child_by_field_name("attribute"),
            "identifier" => Some(node),
            _ => None,
        };
        words.push(name.map_or("", |name| &source[name.byte_range()]));
    }
    words.reverse();
    words
}

fn is_decorated_class(node: Node<'_>) -> bool {
    let definition = node.child_by_field_name("definition");
    definition.is_some_and(|definition| definition.kind() == "class_definition")
}

/// The test that the function `node` in `around` is, or a group without a name, so that a
/// skip in it is about no other test.
fn function<'t>(node: Node<'t>, around: &[Node<'t>], source: &str) -> Role<'t> {
    let name = name(node, source);
    if SETUPS.contains(&name) {
        return Role::Other;
    }
    let mut scope = Scope {
        name: name.to_owned(),
        ..Scope::default()
    };
    let decorated = around
        .last()
        .filter(|node| node.kind() == "decorated_definition");
    let decorators = decorated.map_or_else(Vec::new, |node| items(*node));
    let mut is_fixture = false;
    for decorator in decorators.iter().filter(|node| node.kind() == "decorator") {
        for decorator in items(*decorator) {
            is_fixture |= called(decorator, source).last() == Some(&"fixture");
            read_marker(decorator, &mut scope, source);
        }
    }
    if is_fixture || !name.starts_with("test") {
        return Role::Group(Scope::default());
    }
    let conditions = around.array_windows();
    let conditions = conditions.filter_map(|&[outer, inner]| decides(outer, inner, source));
    scope.conditions.extend(conditions);
    let class = around
        .iter()
        .rfind(|node| node.kind() == "class_definition");
    if class.is_some_and(|class| !is_test_class(*class, source)) {
        scope.conditions.push("taken over by a class".to_owned());
    }
    let code = ["parameters", "body"].map(|field| node.child_by_field_name(field));
    scope.body = code.into_iter().flatten().collect();
    Role::Test(scope)
}

fn is_test_class(class: Node<'_>, source: &str) -> bool {
    let bases = class.child_by_field_name("superclasses");
    let bases = bases.map_or_else(Vec::new, items);
    let is_base = |base: &Node<'_>| {
        base.kind() != "keyword_argument" && &source[base.byte_range()] != "object"
    };
    name(class, source).starts_with("Test") || bases.iter().any(is_base)
}

/// What `marks` say about every test that they reach.
fn marker<'t>(marks: Vec<Node<'_>>, source: &str) -> Role<'t> {
    let mut scope = Scope::default();
    for mark in marks {
        read_marker(mark, &mut scope, source);
    }
    match scope {
        Scope {
            is_skipped: true, ..
        } => Role::Marker(Vec::new()),
        Scope { conditions, .. } if !conditions.is_empty() => Role::Marker(conditions),
        _ => Role::Other,
    }
}

/// Adds what `mark` says to `scope`, such as `pytest.mark.skip` or `unittest.skipIf(a, "b")`.
fn read_marker(mark: Node<'_>, scope: &mut Scope<'_>, source: &str) {
    let last = called(mark, source).pop().unwrap_or_default();
    let mut conditions = conditions_of(mark, source);
    match last {
        "skip" | "expectedFailure" => conditions.clear(),
        "skipif" | "xfail" => {}
        // The second one says why.
        "skipIf" | "skipUnless" => conditions.truncate(1),
        // Those of Django, which ask what the database can do.
        _ if last.starts_with("skipIf") || last.starts_with("skipUnless") => {}
        _ => return,
    }
    if conditions.is_empty() {
        scope.is_skipped = true;
    } else {
        let condition = format!("{last} {}", conditions.join(", "));
        scope.conditions.push(condition);
    }
}

/// What the call `mark` gets, apart from what it gets by a name other than `condition`.
fn conditions_of(mark: Node<'_>, source: &str) -> Vec<String> {
    let arguments = mark.child_by_field_name("arguments");
    let arguments = arguments.map_or_else(Vec::new, items).into_iter();
    let conditions = arguments.filter_map(|argument| {
        if argument.kind() != "keyword_argument" {
            return Some(argument);
        }
        let is_condition = name(argument, source) == "condition";
        { argument.child_by_field_name("value") }.filter(|_| is_condition)
    });
    conditions
        .map(|condition| code(condition, source))
        .collect()
}

/// What the call `node` is for the tests.
fn call<'t>(node: Node<'_>, source: &str) -> Role<'t> {
    let words = called(node, source);
    let words = words.strip_prefix(&["pytest"]).unwrap_or(&words);
    match *words {
        ["skip" | "xfail"] | [_, "skipTest"] => Role::Marker(Vec::new()),
        ["importorskip"] => Role::Marker(vec![code(node, source)]),
        ["raises" | "warns" | "deprecated_call" | "fail"] | ["self", "fail"] => Role::Assertion,
        [.., last] if last.starts_with("assert") => Role::Assertion,
        _ => Role::Other,
    }
}

/// What has to hold for `inner` to run whenever `outer` does, see [`Language::condition`].
fn condition(outer: Node<'_>, inner: Node<'_>, source: &str) -> Option<String> {
    match outer.kind() {
        "for_statement" | "while_statement" => Some("a loop".to_owned()),
        "lambda" => Some("lambda".to_owned()),
        // Nothing here tells whether it is called.
        "function_definition" => {
            let name = name(outer, source);
            (!SETUPS.contains(&name)).then(|| format!("def {name}"))
        }
        _ => decides(outer, inner, source),
    }
}

/// The condition of `outer`, such as an `if`, under which `inner` runs, if it has one.
fn decides(outer: Node<'_>, inner: Node<'_>, source: &str) -> Option<String> {
    let is_other = matches!(inner.kind(), "elif_clause" | "else_clause");
    match outer.kind() {
        "if_statement" | "elif_clause" | "except_clause" | "case_clause"
            if is_other || inner.kind() == "block" =>
        {
            let before = items(outer).into_iter();
            let before = before.take_while(|node| !matches!(node.kind(), "block" | "elif_clause"));
            let before: Vec<_> = before.map(|node| code(node, source)).collect();
            let end = if is_other { " else" } else { "" };
            Some(format!("{} {}{end}", outer.kind(), before.join(" ")))
        }
        "conditional_expression" => match items(outer)[..] {
            [value, condition, _] if inner == value => {
                Some(format!("if {}", code(condition, source)))
            }
            [_, condition, other] if inner == other => {
                Some(format!("if {} else", code(condition, source)))
            }
            _ => None,
        },
        "boolean_operator" if outer.child_by_field_name("right") == Some(inner) => {
            let left = code(outer.child_by_field_name("left")?, source);
            let operator = outer.child_by_field_name("operator")?.kind();
            Some(format!("{left} {operator}"))
        }
        _ => None,
    }
}
