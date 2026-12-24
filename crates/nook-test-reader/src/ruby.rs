//! The tests of Ruby: those of `RSpec`, of Minitest with and without Rails, and of test-unit.
//!
//! A test is a call such as `it "adds" do` or `test "adds" do`, or a method whose name starts
//! with `test_`. All of these programs use different names, so nothing looks at what a file
//! requires. A test of `RSpec` without a block is pending, so it never runs.
//!
//! The tests in shared examples, in a module, and in a class without a base class run only if
//! something else takes them over, so that is a condition of them. What takes them over, such
//! as `it_behaves_like "a list"` or `include ListTests`, counts as a test without assertions,
//! because the tests are gone with it. Nothing here follows it to the shared ones.
//!
//! What the metadata of a group says about skipping, and a skip in `before` or `setup`, counts
//! for every test that it reaches. A pending test is skipped, because it cannot fail.
//!
//! The metadata does not belong to the code of a test.
//!
//! These count as assertions:
//!
//! - `expect(a).to`, `not_to`, and `to_not`, also after `is_expected`. `expect(a)` alone checks
//!   nothing.
//! - `should` and `should_not`.
//! - `assert`, `refute`, `flunk`, and what starts with `assert_`, `refute_`, `must_`, `wont_`,
//!   or `expect_`.

use tree_sitter::Node;

use crate::walk::{Language, Place, Role, Scope, text};

pub(crate) static RUBY: Language = Language {
    name: "Ruby",
    is_test_file,
    grammar: tree_sitter_ruby::LANGUAGE,
    role,
    condition,
};

/// The names of the blocks and the methods that run before every test of their group, so that a
/// skip in one is about all of these tests.
const SETUPS: &[&str] = &[
    "before",
    "prepend_before",
    "append_before",
    "around",
    "background",
    "setup",
    "before_setup",
    "startup",
];

/// The condition of a test that runs only where something else asks for it.
const TAKEN_OVER: &str = "taken over by another group";

/// What a call makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Test,
    Group,
    /// A group whose tests run only in the groups that take them over.
    Shared,
    /// It runs the tests of a shared group or of a module.
    Taking,
}

/// Whether a test file has this name, or is in a directory for tests, where shared examples and
/// modules with tests are too. What is in `fixtures` is read by tests and can be wrong on
/// purpose.
fn is_test_file(path: &str) -> bool {
    let (directories, name) = path.rsplit_once('/').unwrap_or(("", path));
    let mut directories = directories.split('/');
    let Some(stem) = name.strip_suffix(".rb") else {
        return false;
    };
    let is_left_out = |part: &str| part == "fixtures" || part.starts_with('.');
    !directories.clone().any(is_left_out)
        && (stem.ends_with("_test")
            || stem.ends_with("_spec")
            || directories.any(|part| matches!(part, "test" | "spec")))
}

fn role<'t>(place: &Place<'_, 't>) -> Role<'t> {
    let &Place { path, source } = place;
    let Some(&node) = path.last() else {
        return Role::Other;
    };
    // The word `class` is a node of the same kind as the class.
    if !node.is_named() {
        return Role::Other;
    }
    match node.kind() {
        "program" => Role::Group(Scope::default()),
        "class" | "module" => Role::Group(Scope {
            name: field(node, "name", source).to_owned(),
            ..Scope::default()
        }),
        "method" | "singleton_method" => method(node, path, source),
        "call" => call(node, path, source),
        "identifier" => word(node, path, source),
        // Outside of everything, it ends the file.
        "return" if innermost(path).is_none() => Role::Marker(Vec::new()),
        _ => Role::Other,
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

/// The text of the field `name` of `node`, or nothing if it has none.
fn field<'s>(node: Node<'_>, name: &str, source: &'s str) -> &'s str {
    let field = node.child_by_field_name(name);
    field.map_or("", |field| &source[field.byte_range()])
}

/// What `call` gets, apart from its block.
fn arguments(call: Node<'_>) -> Vec<Node<'_>> {
    let arguments = call.child_by_field_name("arguments");
    arguments.map_or_else(Vec::new, items)
}

fn is_block(node: Node<'_>) -> bool {
    matches!(node.kind(), "block" | "do_block")
}

/// The text of a string without its quotes, or the code of anything else, on one line.
fn title(node: Node<'_>, source: &str) -> String {
    let last = node.child_count().saturating_sub(1);
    let title = match (node.child(0), node.child(last)) {
        (Some(start), Some(end)) if node.kind() == "string" => {
            source[start.end_byte()..end.start_byte()].to_owned()
        }
        _ => code(node, source),
    };
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What `call` makes by its name alone, and that name without the `f` that focuses it or the
/// `x` that skips it.
fn kind<'s>(call: Node<'_>, source: &'s str) -> Option<(Kind, &'s str)> {
    if !matches!(field(call, "receiver", source), "" | "RSpec" | "::RSpec") {
        return None;
    }
    let word = field(call, "method", source);
    let marked = word.strip_prefix(['f', 'x']).unwrap_or(word);
    let (kind, name) = match marked {
        "it" | "specify" | "example" | "scenario" => (Kind::Test, marked),
        "describe" | "context" | "feature" => (Kind::Group, marked),
        _ => match word {
            "test" | "its" => (Kind::Test, word),
            "feature" | "sub_test_case" | "example_group" => (Kind::Group, word),
            "shared_examples" | "shared_examples_for" | "shared_context" => (Kind::Shared, word),
            "it_behaves_like" | "it_should_behave_like" | "include_examples" => {
                (Kind::Taking, word)
            }
            _ => return None,
        },
    };
    Some((kind, name))
}

fn is_group(node: Node<'_>, source: &str) -> bool {
    matches!(kind(node, source), Some((Kind::Group | Kind::Shared, _)))
}

fn is_definition(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "class" | "module" | "singleton_class" | "method" | "singleton_method"
    )
}

/// The innermost class, module, method, or call with a block that the last node of `path` is in.
fn innermost<'t>(path: &[Node<'t>]) -> Option<Node<'t>> {
    let mut pairs = path.array_windows().rev();
    let found = pairs.find(|&&[outer, inner]| is_definition(outer) || is_block(inner));
    found.map(|[outer, _]| *outer)
}

/// Like [`innermost`], but without the calls that make neither a test nor a group, such as
/// `each` or `included`.
fn owner<'t>(path: &[Node<'t>], source: &str) -> Option<Node<'t>> {
    let mut pairs = path.array_windows().rev();
    let found = pairs.find(|&&[outer, inner]| {
        is_definition(outer) || is_block(inner) && kind(outer, source).is_some()
    });
    found.map(|[outer, _]| *outer)
}

/// What `call`, the last node of `path`, says about the test or the group that it makes. `None`
/// if it makes neither.
fn declared<'t>(call: Node<'t>, path: &[Node<'t>], source: &str) -> Option<(Kind, Scope<'t>)> {
    let word = field(call, "method", source);
    let arguments = arguments(call);
    let first = arguments.first().copied();
    let is_first = |is_it: fn(&str) -> bool| first.is_some_and(|it| is_it(&title(it, source)));
    let (kind, name) = match word {
        // In a group, these make a test. In a test, they are about that test.
        "skip" | "pending" | "focus" if innermost(path).is_some_and(|it| is_group(it, source)) => {
            (Kind::Test, word)
        }
        "define_method" if is_first(|name| name.trim_start_matches(':').starts_with("test_")) => {
            (Kind::Test, word)
        }
        "include"
            if is_first(|name| name.ends_with("Test") || name.ends_with("Tests"))
                && innermost(path).is_some_and(|it| it.kind() == "class") =>
        {
            (Kind::Taking, word)
        }
        _ => kind(call, source)?,
    };
    let block = call.child_by_field_name("block");
    let given = arguments.iter().find(|it| it.kind() == "block_argument");
    let body = block.or(given.copied());
    let is_text = |it: Node<'_>| matches!(it.kind(), "string" | "chained_string");
    let is_declared = match kind {
        Kind::Taking => first.is_some(),
        // In Rails, such a test fails.
        Kind::Test if name != "test" => body.is_some() || first.is_some_and(is_text),
        _ => body.is_some(),
    };
    if !is_declared {
        return None;
    }

    let mut scope = Scope {
        is_focused: word == "focus"
            || word != name && word.starts_with('f')
            || is_after_focus(call, source),
        ..Scope::default()
    };
    if kind == Kind::Taking {
        scope.name = first.map_or_else(String::new, |it| format!("{word} {}", title(it, source)));
        scope.body = arguments;
        scope.body.extend(block);
        return Some((kind, scope));
    }
    let is_marked = word != name && word.starts_with('x') || matches!(word, "skip" | "pending");
    scope.is_skipped = is_marked || body.is_none();
    // Such as `describe Cart, "#total", :slow`.
    let names = arguments.iter().enumerate().take_while(|(at, it)| {
        !matches!(it.kind(), "pair" | "block_argument")
            && (*at == 0 || it.kind() != "simple_symbol")
    });
    let names: Vec<_> = names.map(|(_, name)| title(*name, source)).collect();
    scope.name = if names.is_empty() {
        name.to_owned()
    } else {
        names.join(" ")
    };
    for data in &arguments {
        // The first one is the name, also if it is a symbol.
        if data.kind() == "pair" || data.kind() == "simple_symbol" && Some(*data) != first {
            read_metadata(*data, &mut scope, source);
        }
    }
    scope.body = body.into_iter().collect();
    Some((kind, scope))
}

/// Adds what `data` of a test or a group says to `scope`, such as `skip: true` or `:focus`.
fn read_metadata(data: Node<'_>, scope: &mut Scope<'_>, source: &str) {
    let key = data.child_by_field_name("key").unwrap_or(data);
    let key = &source[key.byte_range()];
    let value = data.child_by_field_name("value");
    let known = match value.map_or("true", |value| value.kind()) {
        "true" | "string" | "simple_symbol" => Some(true),
        "false" | "nil" => Some(false),
        _ => None,
    };
    let key = key.trim_matches([':', '"', '\'']);
    let skips_if = match key {
        "skip" | "pending" | "unless" => true,
        "if" => false,
        "focus" => {
            scope.is_focused |= known != Some(false);
            return;
        }
        _ => return,
    };
    if let Some(known) = known {
        scope.is_skipped |= known == skips_if;
    } else {
        let value = value.map_or_else(String::new, |value| code(value, source));
        scope.conditions.push(format!("{key} {value}"));
    }
}

/// What the call `node`, the last one of `path`, is for the tests.
fn call<'t>(node: Node<'t>, path: &[Node<'t>], source: &str) -> Role<'t> {
    let word = field(node, "method", source);
    match declared(node, path, source) {
        Some((Kind::Test | Kind::Taking, scope)) => test(scope, path, source),
        // The word itself says what skips all of its tests, see [`word`].
        Some((kind, scope)) => Role::Group(Scope {
            is_skipped: false,
            conditions: match kind {
                Kind::Shared => vec![TAKEN_OVER.to_owned()],
                _ => Vec::new(),
            },
            ..scope
        }),
        None if node.child_by_field_name("receiver").is_some() => {
            let compared = node.child_by_field_name("receiver");
            let compared = compared.map_or("", |it| match it.kind() {
                "call" => field(it, "method", source),
                _ => &source[it.byte_range()],
            });
            let is_compared = matches!(compared, "expect" | "is_expected")
                && matches!(word, "to" | "not_to" | "to_not");
            if is_compared || is_assertion(word) {
                Role::Assertion
            } else {
                Role::Other
            }
        }
        None => match word {
            // They say when it is skipped.
            "omit_if" | "omit_unless" | "skip_until" => Role::Marker(vec![code(node, source)]),
            _ => reached(word),
        },
    }
}

/// What it is for the tests that the method `word` is called without a receiver.
fn reached<'t>(word: &str) -> Role<'t> {
    match word {
        "skip" | "pending" | "omit" | "pend" => Role::Marker(Vec::new()),
        _ if is_assertion(word) => Role::Assertion,
        _ => Role::Other,
    }
}

fn is_assertion(word: &str) -> bool {
    let starts = ["assert_", "refute_", "must_", "wont_", "expect_"];
    matches!(
        word,
        "assert" | "refute" | "flunk" | "should" | "should_not"
    ) || starts.iter().any(|start| word.starts_with(start))
}

/// The test that `scope` describes, with what the code around it in `path` says about it.
fn test<'t>(mut scope: Scope<'t>, path: &[Node<'t>], source: &str) -> Role<'t> {
    let conditions = path.array_windows();
    let conditions = conditions.filter_map(|&[outer, inner]| decides(outer, inner, source));
    scope.conditions.extend(conditions);
    let is_taken_over = owner(path, source).is_some_and(|owner| {
        owner.kind() == "module"
            || owner.kind() == "class" && owner.child_by_field_name("superclass").is_none()
    });
    if is_taken_over {
        scope.conditions.push(TAKEN_OVER.to_owned());
    }
    Role::Test(scope)
}

/// Whether the line before `node` is only the word `focus`, as minitest-focus has it.
fn is_after_focus(node: Node<'_>, source: &str) -> bool {
    let before = &source[..node.start_byte()];
    let before = before.trim_end_matches(|c: char| c.is_whitespace() || c == ';');
    before.rsplit(['\n', ';']).next().map(str::trim) == Some("focus")
}

/// The test that the method `node`, the last one of `path`, is, or a group without a name, so
/// that a skip in it is about no other test. Nothing here tells whether it is called.
fn method<'t>(node: Node<'t>, path: &[Node<'t>], source: &str) -> Role<'t> {
    let name = field(node, "name", source);
    if SETUPS.contains(&name) {
        return Role::Other;
    }
    // Such as `focus def test_adds`.
    let word = match path {
        [.., call, _, _] => field(*call, "method", source),
        _ => "",
    };
    let is_in_group = owner(path, source)
        .is_some_and(|owner| matches!(owner.kind(), "class" | "module") || is_group(owner, source));
    let is_test = node.kind() == "method"
        && name.starts_with("test_")
        && !matches!(word, "private" | "protected")
        && is_in_group;
    if !is_test {
        return Role::Group(Scope {
            conditions: vec![format!("def {name}")],
            ..Scope::default()
        });
    }
    let body = ["parameters", "body"].map(|field| node.child_by_field_name(field));
    let scope = Scope {
        name: name.to_owned(),
        body: body.into_iter().flatten().collect(),
        is_focused: word == "focus" || is_after_focus(node, source),
        ..Scope::default()
    };
    test(scope, path, source)
}

/// What the name `node`, the last one of `path`, is for the tests. That of a call that makes a
/// group says what its metadata does to every test in it. One that is alone can be a call.
fn word<'t>(node: Node<'t>, path: &[Node<'t>], source: &str) -> Role<'t> {
    let [around @ .., _] = path else {
        return Role::Other;
    };
    let Some(&parent) = around.last() else {
        return Role::Other;
    };
    // Only a call has such a field.
    if parent.child_by_field_name("method") == Some(node) {
        return match declared(parent, around, source) {
            Some((Kind::Group | Kind::Shared, scope))
                if scope.is_skipped || !scope.conditions.is_empty() =>
            {
                let conditions = scope.conditions.into_iter();
                Role::Marker(conditions.filter(|_| !scope.is_skipped).collect())
            }
            _ => Role::Other,
        };
    }
    // Elsewhere, it is more likely a variable.
    let is_statement = match parent.kind() {
        "program"
        | "body_statement"
        | "block_body"
        | "begin"
        | "then"
        | "else"
        | "ensure"
        | "do"
        | "parenthesized_statements" => true,
        "method" | "while_modifier" | "until_modifier" => {
            parent.child_by_field_name("body") == Some(node)
        }
        _ => decides(parent, node, source).is_some(),
    };
    if is_statement {
        reached(&source[node.byte_range()])
    } else {
        Role::Other
    }
}

/// What has to hold for `inner` to run whenever `outer` does, see [`Language::condition`].
fn condition(outer: Node<'_>, inner: Node<'_>, source: &str) -> Option<String> {
    match outer.kind() {
        "while" | "until" | "for" | "while_modifier" | "until_modifier" => {
            Some("a loop".to_owned())
        }
        "lambda" => Some("lambda".to_owned()),
        "call" if is_block(inner) => {
            let word = field(outer, "method", source);
            (!SETUPS.contains(&word)).then(|| word.to_owned())
        }
        _ => decides(outer, inner, source),
    }
}

/// The condition of `outer`, such as an `if`, under which `inner` runs, if it has one.
fn decides(outer: Node<'_>, inner: Node<'_>, source: &str) -> Option<String> {
    let field = |name| outer.child_by_field_name(name);
    let is = |name| field(name) == Some(inner);
    match outer.kind() {
        "if" | "unless" | "elsif" | "conditional" | "if_modifier" | "unless_modifier"
            if !is("condition") =>
        {
            let word = if outer.kind().starts_with("unless") {
                "unless"
            } else {
                "if"
            };
            let end = if is("alternative") { " else" } else { "" };
            Some(format!("{word} {}{end}", code(field("condition")?, source)))
        }
        "binary" if is("right") => {
            let operator = field("operator")?.kind();
            let is_deciding = matches!(operator, "&&" | "||" | "and" | "or");
            is_deciding.then_some(())?;
            Some(format!("{} {operator}", code(field("left")?, source)))
        }
        "when" | "in_clause" if is("body") => {
            let before = items(outer).into_iter().take_while(|node| *node != inner);
            let before: Vec<_> = before.map(|node| code(node, source)).collect();
            Some(format!("when {}", before.join(", ")))
        }
        "case" | "case_match" if inner.kind() == "else" => {
            let value = field("value").map_or_else(String::new, |value| code(value, source));
            Some(format!("case {value} else"))
        }
        "rescue" if is("body") => Some("rescue".to_owned()),
        "rescue_modifier" if is("handler") => Some("rescue".to_owned()),
        _ => None,
    }
}
