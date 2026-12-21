//! Tests that a reader of what `gh` prints refuses every answer that it cannot read.
//!
//! A test gives one complete, valid answer and the few places where GitHub may leave
//! something out. [`assert_malformed_answers_refused`] changes every value of the answer
//! in turn: to `null`, to a value of another JSON type, and away. A change that the
//! reader accepts must be one that the test named, with its reason. So a reader that goes
//! on with a default, such as a missing `pageInfo` read as "no more pages", fails the test.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::agent::write_executable;

/// A way to change one value of an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Change {
    /// The value is `null`.
    Null,
    /// The key is not in the object.
    Missing,
    /// The value has another JSON type than it should.
    OtherType,
}

/// What a test names as allowed at one path.
#[derive(Debug, Clone, Copy)]
pub struct Allow {
    /// Where, from the root. An object key follows a dot, and an array has `[]`, so
    /// `data.items[].name` is the `name` of every item of `items`.
    pub path: &'static str,
    /// The changes that the reader accepts there.
    pub changes: &'static [Change],
    /// Why GitHub can say so, or why nothing depends on the value.
    pub why: &'static str,
}

impl Allow {
    /// `null` is allowed at `path`, because GitHub documents the field as nullable.
    #[must_use]
    pub const fn null(path: &'static str, why: &'static str) -> Self {
        Self {
            path,
            changes: &[Change::Null],
            why,
        }
    }

    /// `null` and a missing key are both allowed at `path`.
    #[must_use]
    pub const fn null_or_missing(path: &'static str, why: &'static str) -> Self {
        Self {
            path,
            changes: &[Change::Null, Change::Missing],
            why,
        }
    }

    /// A missing key is allowed at `path`, but not `null`.
    #[must_use]
    pub const fn missing(path: &'static str, why: &'static str) -> Self {
        Self {
            path,
            changes: &[Change::Missing],
            why,
        }
    }

    /// Every change is allowed at `path`, because the reader does not read it.
    #[must_use]
    pub const fn unread(path: &'static str, why: &'static str) -> Self {
        Self {
            path,
            changes: &[Change::Null, Change::Missing, Change::OtherType],
            why,
        }
    }
}

/// One changed copy of a valid answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Variation {
    /// The path of the value, as in [`Allow::path`].
    pub path: String,
    /// What was done to it.
    pub change: Change,
    /// The whole answer after the change.
    pub answer: Value,
}

/// Every change of every value of `valid`: to `null`, to a value of each other JSON type,
/// and, for the value of an object, away. An item of an array is changed but not removed,
/// because a shorter list is still a list. The answer as a whole is changed too, at the
/// path `""`.
#[must_use]
pub fn variations(valid: &Value) -> Vec<Variation> {
    let mut all = Vec::new();
    let mut at = Vec::new();
    walk(valid, &mut at, valid, &mut all);
    all
}

/// One value of every other JSON type than `value` has, except `null`.
fn other_types(value: &Value) -> impl Iterator<Item = Value> {
    let samples = [json!(true), json!(7), json!("x"), json!([]), json!({})];
    let own = std::mem::discriminant(value);
    samples
        .into_iter()
        .filter(move |sample| std::mem::discriminant(sample) != own)
}

/// A step of a path to a value inside an answer.
#[derive(Debug, Clone)]
enum Step {
    Key(String),
    Index(usize),
}

fn walk(valid: &Value, at: &mut Vec<Step>, value: &Value, all: &mut Vec<Variation>) {
    let path = path_of(at);
    let mut changed = Vec::new();
    if !value.is_null() {
        changed.push((Change::Null, Some(Value::Null)));
    }
    changed.extend(other_types(value).map(|other| (Change::OtherType, Some(other))));
    changed.push((Change::Missing, None));
    for (change, to) in changed {
        if let Some(answer) = replaced(valid, at, to) {
            all.push(Variation {
                path: path.clone(),
                change,
                answer,
            });
        }
    }
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                at.push(Step::Key(key.clone()));
                walk(valid, at, child, all);
                at.pop();
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                at.push(Step::Index(index));
                walk(valid, at, child, all);
                at.pop();
            }
        }
        _ => {}
    }
}

/// `valid` with the value at `at` set to `to`, or removed if that is `None`. Nothing if
/// that is no change: the whole answer and an item of an array are not removed.
fn replaced(valid: &Value, at: &[Step], to: Option<Value>) -> Option<Value> {
    let mut answer = valid.clone();
    let Some((last, parents)) = at.split_last() else {
        return to;
    };
    let mut parent = &mut answer;
    for step in parents {
        parent = match step {
            Step::Key(key) => &mut parent[key.as_str()],
            Step::Index(index) => &mut parent[*index],
        };
    }
    match (last, to) {
        (Step::Key(key), Some(to)) => parent[key.as_str()] = to,
        (Step::Key(key), None) => {
            parent.as_object_mut()?.remove(key);
        }
        (Step::Index(index), Some(to)) => parent[*index] = to,
        (Step::Index(_), None) => return None,
    }
    Some(answer)
}

fn path_of(at: &[Step]) -> String {
    let mut path = String::new();
    for step in at {
        match step {
            Step::Key(key) => {
                if !path.is_empty() {
                    path.push('.');
                }
                path += key;
            }
            Step::Index(_) => path += "[]",
        }
    }
    path
}

/// Checks a reader against every [`Variation`] of `valid`. `reads` gives the bytes that
/// `gh` prints to the reader and says whether it went on with them.
///
/// The reader must go on with `valid`, and with exactly the changes that `allowed` names.
/// An allowed change that it refuses is a mistake of the test, so the list cannot go
/// stale. Also bytes that are no JSON are tried: nothing, text, and half of the answer.
///
/// # Panics
///
/// Panics with every change that was judged wrongly, or if an [`Allow`] names a path that
/// `valid` does not have.
pub fn assert_malformed_answers_refused(
    valid: &Value,
    allowed: &[Allow],
    mut reads: impl FnMut(&[u8]) -> bool,
) {
    let all = variations(valid);
    for allow in allowed {
        assert!(
            all.iter().any(|found| found.path == allow.path),
            "{} is not in the valid answer: {}",
            allow.path,
            allow.why
        );
    }
    let mut wrong = Vec::new();
    if !reads(valid.to_string().as_bytes()) {
        wrong.push("the valid answer is refused".to_owned());
    }
    let text = valid.to_string();
    let broken = [
        ("an empty answer", String::new()),
        ("text", "this is not JSON".to_owned()),
        ("half of the answer", text[..text.len() / 2].to_owned()),
        ("two answers", format!("{text}{text}")),
    ];
    for (what, bytes) in broken {
        if reads(bytes.as_bytes()) {
            wrong.push(format!("{what} is accepted"));
        }
    }
    for found in &all {
        let permitted = allowed
            .iter()
            .any(|allow| allow.path == found.path && allow.changes.contains(&found.change));
        let accepted = reads(found.answer.to_string().as_bytes());
        match (permitted, accepted) {
            (false, true) => wrong.push(format!(
                "accepted: {:?} at `{}`, which is not allowed",
                found.change, found.path
            )),
            (true, false) => wrong.push(format!(
                "refused: {:?} at `{}`, which the test allows",
                found.change, found.path
            )),
            _ => {}
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A `gh` that prints what a test says, whatever it is asked, and ends with 0. Put its
/// directory first in `PATH`.
#[derive(Debug)]
pub struct FixedGh {
    dir: PathBuf,
}

impl FixedGh {
    /// Writes `gh` into a directory of `home`.
    ///
    /// # Panics
    ///
    /// Panics if the files cannot be written.
    #[must_use]
    pub fn new(home: &Path) -> Self {
        let dir = home.join("fixed-gh");
        fs::create_dir_all(&dir).expect("the directory should be created");
        let script = format!("#!/bin/sh\ncat '{}'\n", dir.join("answer").display());
        write_executable(&dir.join("gh"), &script);
        let gh = Self { dir };
        gh.print(b"");
        gh
    }

    /// The `PATH` in which `gh` is the first program.
    ///
    /// # Panics
    ///
    /// Panics if `PATH` is not set.
    #[must_use]
    pub fn path(&self) -> String {
        let path = std::env::var("PATH").expect("PATH should be set");
        format!("{}:{path}", self.dir.display())
    }

    /// From now on `gh` prints `bytes`.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn print(&self, bytes: &[u8]) {
        fs::write(self.dir.join("answer"), bytes).expect("the answer should be written");
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, json};

    use super::*;

    #[test]
    fn every_value_is_changed_to_null_another_type_and_away() {
        let valid = json!({ "a": { "b": 1 }, "c": [true] });
        let paths: Vec<(String, Change)> = variations(&valid)
            .into_iter()
            .map(|found| (found.path, found.change))
            .collect();
        let count = |path: &str, change| {
            paths
                .iter()
                .filter(|p| **p == (path.to_owned(), change))
                .count()
        };
        assert_eq!(count("", Change::Null), 1);
        assert_eq!(count("", Change::Missing), 0);
        assert_eq!(count("a.b", Change::Missing), 1);
        assert_eq!(count("a.b", Change::OtherType), 4);
        assert_eq!(count("c", Change::OtherType), 4);
        assert_eq!(count("c[]", Change::Null), 1);
        assert_eq!(count("c[]", Change::Missing), 0);
        let removed = variations(&valid)
            .into_iter()
            .find(|found| found.path == "a.b" && found.change == Change::Missing)
            .unwrap();
        assert_eq!(removed.answer, json!({ "a": {}, "c": [true] }));
    }

    #[test]
    #[should_panic(expected = "accepted: Null at `a`")]
    fn a_reader_that_goes_on_is_caught() {
        let valid = json!({ "a": 1 });
        assert_malformed_answers_refused(&valid, &[], |_| true);
    }

    #[test]
    #[should_panic(expected = "refused: Null at `a`, which the test allows")]
    fn an_allowance_that_is_not_true_is_caught() {
        let valid = json!({ "a": 1 });
        let allowed = [Allow::null("a", "it is not")];
        assert_malformed_answers_refused(&valid, &allowed, |bytes| {
            serde_json::from_slice::<Map<String, Value>>(bytes)
                .is_ok_and(|map| map.get("a").is_some_and(Value::is_number))
        });
    }
}
