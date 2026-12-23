//! Going through the syntax tree of a file once, for every language.
//!
//! No function here calls itself, so a file that an agent wrote cannot exhaust the stack.

use std::collections::BTreeMap;

use tree_sitter::{Node, ParseOptions, ParseState, Parser};
use tree_sitter_language::LanguageFn;

use crate::Test;

/// How deep the syntax tree may be. A block in a block is about four deeper.
const MAX_DEPTH: usize = 1024;

/// How many bytes the names, the code, and the conditions of all tests of a file may take.
/// Each test has a copy of what is around it, so a small file could otherwise fill the memory.
const MAX_TEXT: usize = 16 * 1024 * 1024;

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
    /// about the nodes between a [`Role::Skip`] and the test or group that it is in.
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
    Group(Scope),
    /// It is a test, whose code is these nodes.
    Test(Scope, Vec<Node<'t>>),
    /// What is around it, a test or every test of a group, does not run if this is reached.
    Skip,
    /// What is around it keeps the tests that are not focused from running.
    Focus,
    /// Part of the test around it does not run, for this reason.
    Condition(String),
    /// It can fail the test around it.
    Assertion,
}

/// What is known about a test or a group where it begins.
#[derive(Debug, Default)]
pub struct Scope {
    /// Its name, without the names of what it is in.
    pub name: String,
    /// Whether it says that it is skipped.
    pub is_skipped: bool,
    /// Whether it says that it is focused.
    pub is_focused: bool,
    /// What has to hold for it to run.
    pub conditions: Vec<String>,
}

impl Language {
    /// The tests in `source`, in the order of the file.
    ///
    /// # Errors
    ///
    /// Says why the tests cannot be found, in words that can follow "because".
    ///
    /// # Panics
    ///
    /// Panics if the grammar was made for another version of the parser.
    pub fn tests_in(&self, source: &str) -> Result<Vec<Test>, String> {
        let mut parser = Parser::new();
        parser
            .set_language(&self.grammar.into())
            .expect("the grammar fits the parser");
        // Stops at the first error. The parser would try to go on after it, which takes
        // minutes for a file of a few megabytes that is made for it.
        let mut wrong_at = 0;
        let mut stop = |state: &ParseState| {
            wrong_at = state.current_byte_offset();
            state.has_error()
        };
        let options = ParseOptions::new().progress_callback(&mut stop);
        let bytes = source.as_bytes();
        let mut read = |at, _| bytes.get(at..).unwrap_or_default();
        let tree = parser.parse_with_options(&mut read, None, Some(options));
        let invalid = |line| format!("it is not valid {} near line {line}", self.name);
        let tree = tree.ok_or_else(|| {
            let before = bytes.iter().take(wrong_at);
            invalid(1 + before.filter(|byte| **byte == b'\n').count())
        })?;

        let mut found = Found::default();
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
                return Err(invalid(place.start_position().row + 1));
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
#[derive(Default)]
struct Found {
    tests: Vec<Test>,
    /// The tests and groups that the current node is in, the innermost last.
    open: Vec<Open>,
    /// How many bytes of [`MAX_TEXT`] are used.
    used: usize,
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
    is_focused: bool,
    /// Each with how often it was found, so that a second skip like the first one counts.
    conditions: BTreeMap<String, usize>,
}

impl Open {
    fn add_condition(&mut self, condition: String) {
        *self.conditions.entry(condition).or_default() += 1;
    }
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
        let (scope, body) = match (language.role)(place) {
            Role::Group(scope) => (scope, None),
            Role::Test(scope, body) => (scope, Some(body)),
            inside => {
                if let Some(open) = self.open.last_mut() {
                    match inside {
                        Role::Skip => skip(open, language, place),
                        Role::Focus => open.is_focused = true,
                        Role::Condition(condition) => open.add_condition(condition),
                        Role::Assertion if open.is_test => self.tests[open.first].assertions += 1,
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
            first: self.tests.len(),
            is_test: body.is_some(),
            is_skipped: scope.is_skipped,
            is_focused: scope.is_focused,
            conditions: BTreeMap::new(),
        };
        for condition in scope.conditions {
            open.add_condition(condition);
        }
        self.open.push(open);
        self.take(name.len())?;
        if let Some(body) = body {
            self.take(body.iter().map(|node| node.byte_range().len()).sum())?;
            let code: Vec<String> = body.iter().map(|part| text(*part, place.source)).collect();
            self.tests.push(Test {
                name,
                line: line(node),
                is_ignored: false,
                is_focused: false,
                conditions: Vec::new(),
                should_panic: false,
                assertions: 0,
                code: code.join(" "),
            });
        }
        Ok(())
    }

    /// Ends the test or group with `depth` nodes in the path to it, if there is one. What
    /// was found in it is about every test in it, also about those before.
    fn leave(&mut self, depth: usize) -> Result<(), String> {
        let Some(open) = self.open.pop_if(|open| open.depth == depth) else {
            return Ok(());
        };
        let numbered =
            |(condition, count)| (1..=count).map(move |number| format!("{condition} ({number})"));
        let conditions: Vec<String> = open.conditions.into_iter().flat_map(numbered).collect();
        let size = conditions
            .iter()
            .map(|text| size_of::<String>() + text.len());
        let size: usize = size.sum();
        let tests = &mut self.tests[open.first..];
        for test in tests.iter_mut() {
            test.is_ignored |= open.is_skipped;
            test.is_focused |= open.is_focused;
        }
        for index in open.first..self.tests.len() {
            self.take(size)?;
            self.tests[index].conditions.extend_from_slice(&conditions);
        }
        Ok(())
    }

    /// Counts `size` more bytes.
    fn take(&mut self, size: usize) -> Result<(), String> {
        self.used += size;
        if self.used > MAX_TEXT {
            return Err("its tests take too much memory".to_owned());
        }
        Ok(())
    }
}

/// Takes note that `open` is skipped at `place`, or when it is.
fn skip(open: &mut Open, language: &Language, place: &Place<'_, '_>) {
    // The test itself, such as a call with its body, is no condition.
    let inside = &place.path[open.depth..];
    let conditions = inside.array_windows();
    let conditions: Vec<String> = conditions
        .filter_map(|&[outer, inner]| (language.condition)(outer, inner, place.source))
        .collect();
    if conditions.is_empty() {
        open.is_skipped = true;
    } else {
        open.add_condition(format!("skipped in {}", conditions.join(", ")));
    }
}

/// The line on which `node` begins, from 1.
fn line(node: Node<'_>) -> u32 {
    u32::try_from(node.start_position().row + 1).unwrap_or(u32::MAX)
}

/// The code of `node` with a space between its tokens and without comments, so that it
/// does not depend on how it is formatted.
pub(crate) fn text(node: Node<'_>, source: &str) -> String {
    let mut text = String::new();
    let mut cursor = node.walk();
    loop {
        let node = cursor.node();
        if !node.is_extra() {
            if cursor.goto_first_child() {
                continue;
            }
            text.push_str(&source[node.byte_range()]);
            text.push(' ');
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return text;
            }
        }
    }
}
