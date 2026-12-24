//! Going through the syntax tree of a file once, for every language.
//!
//! No function here calls itself, so a file that an agent wrote cannot exhaust the stack.

use std::collections::BTreeMap;
use std::fmt::Display;

use tree_sitter::{Node, ParseOptions, ParseState, Parser};
use tree_sitter_language::LanguageFn;

use crate::{Focus, Marker, Test, Tests};

/// How deep the syntax tree may be. A block in a block is about four deeper.
const MAX_DEPTH: usize = 1024;

/// How many bytes the names, the code, and the conditions of all tests of a file may take.
/// Each test has a copy of what is around it, so a small file could otherwise fill the memory.
const MAX_TEXT: usize = 16 << 20;

/// What a language needs so that its tests are found.
pub struct Language {
    /// What people call it.
    pub name: &'static str,
    /// Whether the file with this path, relative to the repository root, can hold tests
    /// that run.
    pub is_test_file: fn(&str) -> bool,
    /// Its grammar.
    pub grammar: LanguageFn,
    /// What a place is for the tests.
    pub role: for<'t> fn(&Place<'_, 't>) -> Role<'t>,
    /// What has to hold for the second node, a child of the first one, to run whenever the
    /// first one does, such as the condition of an `if` for its block. It is asked only
    /// about the nodes between a [`Role::Skip`] or a [`Role::Marker`] and the test or group
    /// that it is in.
    pub condition: fn(Node<'_>, Node<'_>, &str) -> Option<String>,
}

/// A node of the syntax tree with everything around it.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a, 't> {
    /// The nodes from the root to this one.
    pub path: &'a [Node<'t>],
    /// The whole file.
    pub source: &'a str,
}

/// What a place in a file is for the tests.
#[derive(Debug)]
pub enum Role<'t> {
    /// Nothing.
    Other,
    /// It can have tests in it. One without a name only bounds what a skip in it is about.
    Group(Scope<'t>),
    /// It is a test.
    Test(Scope<'t>),
    /// What is around it, a test or every test of a group, does not run if this is reached.
    Skip,
    /// Like [`Role::Skip`], but if there are conditions, what is around it runs if they hold.
    /// What it does to all tests of a group is one signal.
    Marker(Vec<String>),
    /// It can fail the test around it.
    Assertion,
    /// It says that so many assertions have to run in the test around it.
    Assertions(usize),
}

/// What is known about a test or a group where it begins.
#[derive(Debug, Default)]
pub struct Scope<'t> {
    /// Its name, without the names of what it is in.
    pub name: String,
    /// Its code after the name. It matters only for a test and for what is focused.
    pub body: Vec<Node<'t>>,
    /// Whether it says that the tests that are not focused do not run.
    pub is_focused: bool,
    /// Whether it says that it is skipped.
    pub is_skipped: bool,
    /// What has to hold for it to run.
    pub conditions: Vec<String>,
}

impl Language {
    /// The tests in `source`.
    ///
    /// # Errors
    ///
    /// Says why the tests cannot be found, in words that can follow "because".
    ///
    /// # Panics
    ///
    /// Panics if the grammar was made for another version of the parser.
    pub fn tests_in(&self, source: &str) -> Result<Tests, String> {
        let mut parser = Parser::new();
        parser
            .set_language(&self.grammar.into())
            .expect("the grammar fits the parser");
        // Stops once the parser knows that there is an error. Until then, it tries several
        // ways to go on, so this can be long after the place of the error, or at the end.
        let mut wrong_at = 0;
        let mut stop = |state: &ParseState| {
            wrong_at = state.current_byte_offset();
            state.has_error()
        };
        let options = ParseOptions::new().progress_callback(&mut stop);
        let bytes = source.as_bytes();
        let mut read = |at, _| bytes.get(at..).unwrap_or_default();
        let tree = parser.parse_with_options(&mut read, None, Some(options));
        let invalid =
            |line: &dyn Display| format!("it is not valid {} near line {line}", self.name);
        let tree = tree.ok_or_else(|| {
            let before = bytes.get(..wrong_at).unwrap_or(bytes);
            invalid(&before.split(|byte| *byte == b'\n').count())
        })?;

        let mut found = Found {
            tests: Tests::default(),
            open: Vec::new(),
            left: MAX_TEXT,
        };
        let mut path = Vec::new();
        let mut cursor = tree.walk();
        loop {
            let node = cursor.node();
            if node.is_error() || node.is_missing() {
                // If the whole file is one error, the last thing that was understood tells
                // more than the first line.
                let last = node
                    .child_count()
                    .checked_sub(1)
                    .filter(|_| path.is_empty());
                let place = last.and_then(|last| node.child(last)).unwrap_or(node);
                return Err(invalid(&line(place)));
            }
            path.push(node);
            if path.len() > MAX_DEPTH {
                return Err("its code is nested too deeply".to_owned());
            }
            let place = Place {
                path: &path,
                source,
            };
            found.enter(self, &place, node)?;
            if cursor.goto_first_child() {
                continue;
            }
            loop {
                found.leave(path.len())?;
                path.pop();
                if cursor.goto_next_sibling() {
                    break;
                }
                if !cursor.goto_parent() {
                    return Ok(found.tests);
                }
            }
        }
    }
}

/// What was found so far.
struct Found {
    tests: Tests,
    /// The tests and groups that the current node is in, the innermost last.
    open: Vec<Open>,
    /// How many bytes of [`MAX_TEXT`] are left.
    left: usize,
}

/// A test or a group whose end is not reached yet.
struct Open {
    /// How many nodes are in the path to it.
    depth: usize,
    /// The names of what it is in and its own, each with `::` after it.
    prefix: String,
    /// The index of the first test in it, which is itself if it is a test.
    first: usize,
    is_test: bool,
    is_skipped: bool,
    /// Each with how often it was found, so that a second skip like the first one counts.
    conditions: BTreeMap<String, usize>,
    markers: Vec<Marker>,
}

impl Open {
    /// Adds `condition`, and returns what [`Test::conditions`] calls it.
    fn add_condition(&mut self, condition: &str) -> String {
        let count = self.conditions.entry(condition.to_owned()).or_default();
        *count += 1;
        numbered(condition, *count)
    }

    /// Takes note of a skip that is reached if `around` holds, which can be empty, and returns
    /// the conditions that it adds.
    fn skip(&mut self, around: &str) -> Vec<String> {
        if around.is_empty() {
            self.is_skipped = true;
            Vec::new()
        } else {
            vec![self.add_condition(&format!("skipped in {around}"))]
        }
    }
}

fn numbered(condition: &str, number: usize) -> String {
    format!("{condition} ({number})")
}

impl Found {
    /// Takes note of what `node`, the last one of `place`, is.
    fn enter(
        &mut self,
        language: &Language,
        place: &Place<'_, '_>,
        node: Node<'_>,
    ) -> Result<(), String> {
        let depth = place.path.len();
        let (scope, is_test) = match (language.role)(place) {
            Role::Group(scope) => (scope, false),
            Role::Test(scope) => (scope, true),
            inside => {
                if let Some(open) = self.open.last_mut() {
                    match inside {
                        Role::Skip => {
                            let around = deciding(open, language, place);
                            take(&mut self.left, around.len())?;
                            open.skip(&around);
                        }
                        Role::Marker(conditions) => {
                            let around = deciding(open, language, place);
                            take(&mut self.left, around.len())?;
                            for condition in &conditions {
                                take(&mut self.left, condition.len())?;
                                take(&mut self.left, around.len())?;
                            }
                            let conditions = if conditions.is_empty() {
                                open.skip(&around)
                            } else {
                                let end = if around.is_empty() { "" } else { " in " };
                                let conditions = conditions.into_iter();
                                conditions
                                    .map(|it| open.add_condition(&format!("{it}{end}{around}")))
                                    .collect()
                            };
                            let line = line(node);
                            open.markers.push(Marker { line, conditions });
                        }
                        Role::Assertion if open.is_test => {
                            self.tests.all[open.first].assertions += 1;
                        }
                        Role::Assertions(count) if open.is_test => {
                            let all = &mut self.tests.all[open.first].assertions;
                            *all = all.saturating_add(count);
                        }
                        _ => {}
                    }
                }
                return Ok(());
            }
        };
        let around = self.open.last().map_or("", |open| &open.prefix);
        let name = format!("{around}{}", scope.name);
        let end = if scope.name.is_empty() { "" } else { "::" };
        let mut open = Open {
            depth,
            prefix: format!("{name}{end}"),
            first: self.tests.all.len(),
            is_test,
            is_skipped: scope.is_skipped,
            conditions: BTreeMap::new(),
            markers: Vec::new(),
        };
        for condition in scope.conditions {
            open.add_condition(&condition);
        }
        self.open.push(open);
        take(&mut self.left, name.len())?;
        if scope.is_focused {
            let code = self.code(&scope.body, place.source)?;
            self.tests.focused.push(Focus {
                name: name.clone(),
                line: line(node),
                code,
            });
        }
        if is_test {
            let code = self.code(&scope.body, place.source)?;
            self.tests.all.push(Test {
                name,
                line: line(node),
                is_ignored: false,
                conditions: Vec::new(),
                markers: Vec::new(),
                should_panic: false,
                assertions: 0,
                code,
                cases: Vec::new(),
            });
        }
        Ok(())
    }

    /// The code of all nodes of `body`, as [`text`] gives it.
    fn code(&mut self, body: &[Node<'_>], source: &str) -> Result<String, String> {
        let size = body.iter().map(|node| node.byte_range().len()).sum();
        take(&mut self.left, size)?;
        let code: Vec<String> = body.iter().map(|part| text(*part, source)).collect();
        Ok(code.join(" "))
    }

    /// Ends the test or group with `depth` nodes in the path to it, if there is one. What
    /// was found in it is about every test in it, also about those before.
    fn leave(&mut self, depth: usize) -> Result<(), String> {
        let Some(open) = self.open.pop_if(|open| open.depth == depth) else {
            return Ok(());
        };
        let each = |(condition, count): (String, usize)| {
            (1..=count).map(move |number| numbered(&condition, number))
        };
        let conditions: Vec<String> = open.conditions.into_iter().flat_map(each).collect();
        let of_markers = open.markers.iter().flat_map(|marker| &marker.conditions);
        let size: usize = conditions.iter().chain(of_markers).map(String::len).sum();
        let size = size + size_of_val(&*open.markers);
        for test in &mut self.tests.all[open.first..] {
            take(&mut self.left, size)?;
            if open.is_skipped {
                test.is_ignored = true;
            }
            test.conditions.extend_from_slice(&conditions);
            test.markers.extend_from_slice(&open.markers);
        }
        Ok(())
    }
}

/// Takes `size` bytes of those that are `left`.
fn take(left: &mut usize, size: usize) -> Result<(), String> {
    let rest = left.checked_sub(size);
    *left = rest.ok_or("its tests take too much memory")?;
    Ok(())
}

/// What decides whether `place` in `open` is reached. Empty if it always is.
fn deciding(open: &Open, language: &Language, place: &Place<'_, '_>) -> String {
    // The test itself, such as a call with its body, is no condition.
    let inside = &place.path[open.depth..];
    let conditions = inside.array_windows();
    let conditions: Vec<String> = conditions
        .filter_map(|&[outer, inner]| (language.condition)(outer, inner, place.source))
        .collect();
    conditions.join(", ")
}

/// The line on which `node` begins, from 1.
fn line(node: Node<'_>) -> u32 {
    u32::try_from(node.start_position().row + 1).unwrap_or(u32::MAX)
}

/// The nodes in `list` without the comments and the punctuation.
pub(crate) fn items(list: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = list.walk();
    let items = list.named_children(&mut cursor);
    items.filter(|item| !item.is_extra()).collect()
}

/// `text` on one line, because a person reads it.
pub(crate) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The code of `node`, as [`text`] gives it, without a space at the end.
pub(crate) fn code(node: Node<'_>, source: &str) -> String {
    text(node, source).trim_end().to_owned()
}

/// The code of `node` with a space between its tokens and without comments, so that it
/// does not depend on how it is formatted.
pub(crate) fn text(node: Node<'_>, source: &str) -> String {
    let mut text = String::new();
    // The nodes that are left, the next one last.
    let mut left = vec![node];
    while let Some(node) = left.pop() {
        // In Ruby, the text of a heredoc can be anywhere, like a comment.
        if node.is_extra() && node.kind() != "heredoc_body" {
            continue;
        }
        // In Python, the text of a string has only its escapes as children.
        if node.child_count() == 0 || node.kind() == "string_content" {
            text.push_str(&source[node.byte_range()]);
            text.push(' ');
            continue;
        }
        let children = left.len();
        left.extend(node.children(&mut node.walk()));
        left[children..].reverse();
    }
    text
}
