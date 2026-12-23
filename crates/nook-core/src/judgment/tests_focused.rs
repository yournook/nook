//! Tests are now focused, such as with `FIt` of Ginkgo, so that the others do not run.
//!
//! The tests that no longer run stay as they were, so nothing else tells about them. A
//! focused test that has another name or is in another file than before is no signal.

use std::collections::HashSet;

use nook_test_reader::Test;

use super::Facts;
use crate::event::{Signal, SignalKind, Subject};

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    let before = facts.other_files.iter().flat_map(|file| &file.before);
    let before = before.flatten().filter(|test| test.is_focused);
    let known: HashSet<&str> = before.flat_map(|test| [&*test.name, &*test.code]).collect();
    let is_new = |test: &&Test| {
        test.is_focused && !known.contains(&*test.name) && !known.contains(&*test.code)
    };
    let mut signals = Vec::new();
    for file in facts.other_files {
        let focused: Vec<&Test> = { file.after.iter().flatten() }.filter(is_new).collect();
        let (Some(first), path) = (focused.first(), &file.path) else {
            continue;
        };
        let (name, line) = (&first.name, first.line);
        let which = match focused.len() {
            1 => format!("the test {name} at {path}:{line} is"),
            count => format!("{count} tests in {path}, the first at line {line}, are"),
        };
        signals.push(Signal {
            kind: SignalKind::TestsFocused,
            subject: Some(Subject::File {
                path: path.clone(),
                line: Some(line),
            }),
            detail: format!("{which} now focused, so that the others do not run"),
        });
    }
    signals
}
