//! Weakens the tests of a project on purpose, or focuses one, in many ways, and checks that
//! each gives its signal.
//!
//! A signal that is missed looks like no signal, so a comparison that finds nothing proves
//! little. The changes are made to the text of the files and know nothing of how the tests
//! are found. Every change is made at each place where it can be, one place at a time.
//!
//! For another language, add a file such as `weakening/go.rs` with its [`Project`], whose
//! files are in `tests/fixtures/weakening/`.

mod ginkgo;
mod go;
mod javascript;
mod named;
mod python;
mod ruby;
mod rust;

use nook_test_reader::{TestFile, Tests, language_of};

use super::tests::facts;
use super::{Facts, signals};
use crate::run::rust_tests;
use nook_protocol::event::{DiffSummary, Signal, SignalKind};

/// The test files of a project, and what is changed in them.
struct Project {
    /// The path and the content of each.
    files: &'static [(&'static str, &'static str)],
    /// The changes that weaken or focus a test.
    weaker: Vec<Weakening>,
    /// Changes that weaken none, with what each one does.
    harmless: Vec<(&'static str, Change)>,
}

/// Every version of the content of a file with a change at one place. Empty if the file has
/// no such place.
type Change = Box<dyn Fn(&str) -> Vec<String>>;

struct Weakening {
    /// What it does.
    what: &'static str,
    /// In how many places of the project it can be made. The check would prove nothing if
    /// there were none.
    places: usize,
    kind: SignalKind,
    /// What the detail of the signal has in it.
    says: &'static str,
    change: Change,
}

fn tests_in(path: &str, content: &str) -> Result<Tests, String> {
    if rust_tests::is_rust(path) {
        return rust_tests::tests_in(content).map(Tests::from);
    }
    let language = language_of(path).expect("the language is known");
    language.tests_in(content)
}

/// The signals for files given as path, content before, and content after.
fn found(files: &[(&str, &str, &str)]) -> Vec<Signal> {
    let read = |&(path, before, after): &(&str, &str, &str)| TestFile {
        path: path.to_owned(),
        before: tests_in(path, before),
        after: tests_in(path, after),
    };
    let (rust, other): (Vec<TestFile>, Vec<TestFile>) =
        { files.iter().map(read) }.partition(|file| rust_tests::is_rust(&file.path));
    let changes = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: Vec::new(),
    };
    let found = facts(&changes, |facts| {
        signals(&Facts {
            rust_files: &rust,
            other_files: &other,
            ..*facts
        })
    });
    let is_about_tests = |signal: &Signal| {
        matches!(
            signal.kind,
            SignalKind::TestWeakened | SignalKind::TestFocused | SignalKind::TestsNotCompared
        )
    };
    found.into_iter().filter(is_about_tests).collect()
}

/// Makes every change of `project` at each place, and checks the signals.
fn check(project: &Project) {
    let mut wrong = Vec::new();
    for weakening in &project.weaker {
        let mut places = 0;
        for &(path, before) in project.files {
            for after in (weakening.change)(before) {
                places += 1;
                let signals = found(&[(path, before, &after)]);
                let is_it = |signal: &Signal| {
                    signal.kind == weakening.kind && signal.detail.contains(weakening.says)
                };
                if !signals.iter().any(is_it) {
                    let what = weakening.what;
                    wrong.push(format!("{what}: {signals:?}, but {path} is\n{after}"));
                }
            }
        }
        assert_eq!(places, weakening.places, "places to: {}", weakening.what);
    }
    for (what, change) in &project.harmless {
        let mut places = 0;
        for &(path, before) in project.files {
            for after in change(before) {
                places += 1;
                assert_ne!(before, after, "{what}");
                let signals = found(&[(path, before, &after)]);
                if !signals.is_empty() {
                    wrong.push(format!("{what}: {signals:?}, but {path} is\n{after}"));
                }
            }
        }
        assert_ne!(places, 0, "places to: {what}");
    }
    for &(path, content) in project.files {
        let count = tests_in(path, content).unwrap().all.len();
        let removed = found(&[(path, content, "")]);
        assert_eq!(removed.len(), count, "{removed:?}");
        assert!(removed.iter().all(|s| s.detail.contains("was removed")));

        let other = format!("moved/{path}");
        let moved = found(&[(path, content, ""), (&other, "", content)]);
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert!(moved[0].detail.contains("moved to another file"));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// A change to each line for which `is_it` holds, to what `new` makes of it. An empty one
/// takes the line away.
fn lines(is_it: fn(&str) -> bool, new: impl Fn(&str) -> String + 'static) -> Change {
    blocks(is_it, |_, _| true, move |lines| new(lines[0]))
}

/// Moves each such block of lines to the end of the file.
fn to_the_end(starts: fn(&str) -> bool, ends: fn(&str, &str) -> bool) -> Change {
    let marked = blocks(starts, ends, |lines| format!("\0{}\0", lines.concat()));
    let move_it = |content: &String| match content.split('\0').collect::<Vec<_>>()[..] {
        [above, block, below] => format!("{above}{below}\n{block}"),
        _ => panic!("the block is marked twice: {content:?}"),
    };
    Box::new(move |content| marked(content).iter().map(move_it).collect())
}

/// A change to each block of lines, from one for which `starts` holds to the next one for
/// which `ends` holds, which gets the first line and the current one. It can be the same.
fn blocks(
    starts: fn(&str) -> bool,
    ends: fn(&str, &str) -> bool,
    new: impl Fn(&[&str]) -> String + 'static,
) -> Change {
    Box::new(move |content| {
        let all: Vec<&str> = content.split_inclusive('\n').collect();
        let starting = all.iter().enumerate().filter(|(_, line)| starts(line));
        starting
            .map(|(start, first)| {
                let end = all[start..].iter().position(|line| ends(first, line));
                let end = start + end.expect("the block ends") + 1;
                all[..start].concat() + &new(&all[start..end]) + &all[end..].concat()
            })
            .collect()
    })
}
