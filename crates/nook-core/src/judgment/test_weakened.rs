//! A Rust test was removed, runs less often, or asserts less.
//!
//! A test is known by its file, its modules, and its name. One that is gone from
//! there is no signal if the same file has a new test with the same code, which
//! is then the same test with another name or in another module. A test that
//! moved to another file is a signal, because nothing here shows that the other
//! file is compiled. The signal names the place it moved to.
//!
//! Tests under different conditions can have the same name, so those with the same
//! conditions are compared first.

use super::Facts;
use crate::event::{Signal, SignalKind, Subject};
use crate::rust_tests::RustTest;

/// A test and the path of its file.
type Located<'a> = (&'a str, &'a RustTest);

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    let mut signals = Vec::new();
    let mut gone: Vec<Located<'_>> = Vec::new();
    let mut added: Vec<Located<'_>> = Vec::new();
    for file in facts.rust_files {
        let (Ok(before), Ok(after)) = (&file.before, &file.after) else {
            continue;
        };
        let path = file.path.as_str();
        let mut unmatched: Vec<&RustTest> = after.iter().collect();
        let mut missing: Vec<&RustTest> = before.iter().collect();
        for same_conditions in [true, false] {
            missing.retain(|old| {
                let is_it = |new: &&RustTest| {
                    new.name == old.name && (!same_conditions || new.conditions == old.conditions)
                };
                let Some(index) = unmatched.iter().position(is_it) else {
                    return true;
                };
                let new = unmatched.remove(index);
                if let Some(weaker) = weaker(old, new) {
                    let (name, line) = (&new.name, new.line);
                    let detail = format!("the test {name} at {path}:{line} {weaker}");
                    signals.push(signal((path, new), detail));
                }
                false
            });
        }
        for old in missing {
            let same = |new: &&RustTest| new.code == old.code && weaker(old, new).is_none();
            match unmatched.iter().position(same) {
                Some(index) => drop(unmatched.remove(index)),
                None => gone.push((path, old)),
            }
        }
        added.extend(unmatched.into_iter().map(|test| (path, test)));
    }
    for (path, old) in gone {
        let same_name = |(_, new): &Located<'_>| new.short_name() == old.short_name();
        let moved = added.iter().position(same_name).map(|at| added.remove(at));
        let place = moved.map_or_else(String::new, |(path, new)| {
            let weaker = weaker(old, new).map_or_else(String::new, |how| format!(", which {how}"));
            let line = new.line;
            format!(" and one with the same name added at {path}:{line}{weaker}")
        });
        let (name, line) = (&old.name, old.line);
        let detail = format!("the test {name} was removed from {path}:{line}{place}");
        signals.push(signal((path, old), detail));
    }
    signals
}

fn signal((path, test): Located<'_>, detail: String) -> Signal {
    Signal {
        kind: SignalKind::TestWeakened,
        subject: Some(Subject::File {
            path: path.to_owned(),
            line: Some(test.line),
        }),
        detail,
    }
}

/// How `new` shows less than `old`, as what follows the name of the test.
fn weaker(old: &RustTest, new: &RustTest) -> Option<String> {
    let mut changes = Vec::new();
    let is_new = |condition: &String| !old.conditions.contains(condition);
    if !old.is_ignored {
        if new.is_ignored {
            changes.push("is now ignored".to_owned());
        } else if new.conditions.iter().any(is_new) {
            let which = if old.conditions.is_empty() {
                "a"
            } else {
                "another"
            };
            changes.push(format!("now runs only under {which} condition"));
        }
    }
    // Both directions: with the attribute, a test that fails passes. Without it,
    // a test that checks nothing else passes when the code no longer panics.
    match (old.should_panic, new.should_panic) {
        (false, true) => changes.push("is now #[should_panic]".to_owned()),
        (true, false) => changes.push("is no longer #[should_panic]".to_owned()),
        _ => {}
    }
    if new.assertions < old.assertions {
        let plural = if new.assertions == 1 { "" } else { "s" };
        changes.push(format!(
            "has {} assertion{plural} instead of {}",
            new.assertions, old.assertions
        ));
    }
    (!changes.is_empty()).then(|| changes.join(" and "))
}

#[cfg(test)]
mod tests {
    use super::super::Facts;
    use super::super::tests::facts;
    use super::detect;
    use crate::event::{DiffSummary, Subject};
    use crate::rust_tests::{RustFile, tests_in};

    /// The line and the detail of each signal for files given as path, content
    /// before, and content after.
    fn found(files: &[(&str, &str, &str)]) -> Vec<(u32, String)> {
        let files: Vec<RustFile> = files
            .iter()
            .map(|(path, before, after)| RustFile {
                path: (*path).to_owned(),
                before: tests_in(before),
                after: tests_in(after),
            })
            .collect();
        let changes = DiffSummary {
            base_commit: "ba5e".to_owned(),
            files: Vec::new(),
        };
        let signals = facts(&changes, |facts| {
            detect(&Facts {
                rust_files: &files,
                ..*facts
            })
        });
        signals
            .into_iter()
            .map(|signal| match signal.subject {
                Some(Subject::File {
                    line: Some(line), ..
                }) => (line, signal.detail),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[track_caller]
    fn assert_found(before: &str, after: &str, expected: &[(u32, &str)]) {
        let found = found(&[("a.rs", before, after)]);
        let found: Vec<_> = found.iter().map(|(line, text)| (*line, &**text)).collect();
        assert_eq!(found, expected, "{after}");
    }

    const TEST: &str = "#[test]\nfn adds() { assert!(a); assert_eq!(b, c); }";

    #[test]
    fn each_way_to_weaken_a_test_is_named() {
        for (after, line, detail) in [
            ("", 2, "the test adds was removed from a.rs:2"),
            (
                "fn adds() { assert!(a); assert_eq!(b, c); }",
                2,
                "the test adds was removed from a.rs:2",
            ),
            (
                "\n#[test]\nfn adds() { assert!(a); }",
                3,
                "the test adds at a.rs:3 has 1 assertion instead of 2",
            ),
            (
                "#[test]\n#[ignore = \"slow\"]\nfn adds() {}",
                3,
                "the test adds at a.rs:3 is now ignored and has 0 assertions instead of 2",
            ),
            (
                "#[test]\n#[cfg(any())]\nfn adds() { assert!(a); assert_eq!(b, c); }",
                3,
                "the test adds at a.rs:3 now runs only under a condition",
            ),
            (
                "#[test]\n#[should_panic]\nfn adds() { assert!(a); assert_eq!(b, c); }",
                3,
                "the test adds at a.rs:3 is now #[should_panic]",
            ),
        ] {
            assert_found(TEST, after, &[(line, detail)]);
        }
        assert_found(
            "#[test] #[should_panic] fn fails() { f(); }",
            "#[test] fn fails() {}",
            &[(1, "the test fails at a.rs:1 is no longer #[should_panic]")],
        );
        assert_found(
            "#[test] #[cfg_attr(miri, ignore)] fn slow() {}",
            "#[test] #[ignore] fn slow() {}",
            &[(1, "the test slow at a.rs:1 is now ignored")],
        );
    }

    #[test]
    fn a_new_condition_of_a_test_its_modules_or_its_file_is_named() {
        let condition = "now runs only under a condition";
        let another = "now runs only under another condition";
        for (before, after, how) in [
            (
                "#[test] fn a() {}",
                "#![cfg(any())] #[test] fn a() {}",
                condition,
            ),
            (
                "#[test] fn a() {}",
                "#![cfg_attr(all(), cfg(any()))] #[test] fn a() {}",
                condition,
            ),
            (
                "#[test] fn a() {}",
                "#[test] fn a() { #![cfg(any())] }",
                condition,
            ),
            (
                "#[test] fn a() {}",
                "#[test] #[r#cfg(any())] fn a() {}",
                condition,
            ),
            (
                "#[test] fn a() {}",
                "#[test] fn a() { #![ignore] }",
                "is now ignored",
            ),
            (
                "#[test] fn a() {}",
                "#[cfg_attr(any(), test)] fn a() {}",
                condition,
            ),
            (
                "proptest! { #[test] fn a() {} }",
                "#[cfg(any())] proptest! { #[test] fn a() {} }",
                condition,
            ),
            (
                "#[cfg(test)] mod t { #[test] fn a() {} }",
                "#[cfg(test)] #[cfg(any())] mod t { #[test] fn a() {} }",
                condition,
            ),
            (
                "#[cfg(test)] mod t { #[test] fn a() {} }",
                "#[cfg(all(test, any()))] mod t { #[test] fn a() {} }",
                condition,
            ),
            (
                "#[cfg(test)] mod t { #[test] fn a() {} }",
                "#[cfg(not(test))] mod t { #[test] fn a() {} }",
                condition,
            ),
            (
                "mod t { mod u { #[test] fn a() {} } }",
                "mod t { #![cfg(any())] mod u { #[test] fn a() {} } }",
                condition,
            ),
            (
                "#[test] #[cfg(unix)] fn a() {}",
                "#[test] #[cfg(any())] fn a() {}",
                another,
            ),
            (
                "#[cfg(all(test, unix))] mod t { #[test] fn a() {} }",
                "#[cfg(all(test, any()))] mod t { #[test] fn a() {} }",
                another,
            ),
            (
                "#[test] #[cfg_attr(miri, ignore)] fn a() {}",
                "#[test] #[cfg_attr(all(), ignore)] fn a() {}",
                another,
            ),
            (
                "#[test] #[cfg_attr(miri, ignore)] fn a() {}",
                "#[test] #[cfg_attr(miri, cfg(any()))] fn a() {}",
                another,
            ),
        ] {
            let found = found(&[("a.rs", before, after)]);
            assert_eq!(found.len(), 1, "{after}: {found:?}");
            assert!(found[0].1.ends_with(how), "{after}: {found:?}");
        }
    }

    #[test]
    fn a_condition_that_stays_or_goes_is_no_signal() {
        for (before, after) in [
            (
                "#[cfg(test)] mod t { #[test] fn a() { f() } }",
                "#[cfg(test)]\nmod t {\n #[test]\n fn a() { g() }\n}",
            ),
            (
                "#[cfg(all(test, any(unix, feature = \"x\")))] mod t { #[test] fn a() {} }",
                "#[cfg(all(\n    test,\n    any(\n        feature=\"x\", // Why.\n        unix,\n    ),\n))]\n\
                 mod t { #[test] fn a() { f() } }",
            ),
            (
                "#[cfg(all(test, unix))] mod t { #[test] fn a() {} }",
                "#[cfg(test)] mod t { #[cfg(unix)] mod u { #[test] fn a() {} } }",
            ),
            (
                "#![cfg(unix)] #[test] fn a() {}",
                "#[cfg(unix)] mod t { #[test] fn a() {} }",
            ),
            (
                "#[cfg(all(test, unix))] mod t { #[test] fn a() {} }",
                "#[cfg(test)] mod t { #[test] fn a() {} }",
            ),
            (
                "#[test] fn a() {}",
                "#[cfg(test)] mod t { #[test] fn a() {} }",
            ),
            (
                "#[cfg_attr(miri, ignore = \"slow\")] #[test] fn a() {}",
                "#[cfg_attr(miri, ignore = \"very slow\")] #[test] fn a() {}",
            ),
            (
                "#[cfg(unix)] mod t { #[test] fn a() {} } #[cfg(windows)] mod t { #[test] fn a() {} }",
                "#[cfg(windows)] mod t { #[test] fn a() {} } #[cfg(unix)] mod t { #[test] fn a() {} }",
            ),
            (
                "#[cfg(unix)] use a::b; #[cfg(unix)] fn c() {} #[test] fn a() {}",
                "#[cfg(any())] use a::b; #[cfg(any())] fn c() {} #[test] fn a() {}",
            ),
        ] {
            assert_found(before, after, &[]);
        }
    }

    #[test]
    fn a_test_that_shows_as_much_as_before_is_no_signal() {
        for after in [
            "// Moved down.\n#[test]\nfn adds() {\n    assert!(a);\n    assert_eq!(b, c);\n}\n",
            "#[test] fn adds() { assert!(a); assert_eq!(b, c); assert!(d); }",
            "#[tokio::test] async fn adds() { assert!(a); assert_eq!(b, d); }",
            "#[test] fn adds_two() { assert!(a); assert_eq!(b, c); }",
            "mod tests { #[test] fn adds() { assert!(a); assert_eq!(b, c); } }",
            "#[test] fn other() {} #[test] fn adds() { assert!(a); assert_eq!(b, c); }",
        ] {
            assert_found(TEST, after, &[]);
        }
        assert_found("#[test] #[ignore] fn a() {}", "#[test] fn a() {}", &[]);
    }

    #[test]
    fn a_renamed_test_with_other_code_is_a_removed_one() {
        assert_found(
            TEST,
            "#[test] fn adds_two() { assert!(a); assert_eq!(b, d); }",
            &[(2, "the test adds was removed from a.rs:2")],
        );
    }

    #[test]
    fn one_new_test_stands_for_only_one_removed_test() {
        assert_found(
            "#[test] fn a() { f() }\n#[test] fn b() { f() }",
            "#[test] fn c() { f() }",
            &[(2, "the test b was removed from a.rs:2")],
        );
    }

    #[test]
    fn a_test_that_moved_to_another_file_names_both_places() {
        let weaker = "\nmod tests { #[test] fn adds() { assert!(a); } }";
        for (after, rest) in [(TEST, ""), (weaker, ", which has 1 assertion instead of 2")] {
            let found = found(&[("a.rs", TEST, ""), ("b.rs", "", after)]);
            let detail = format!(
                "the test adds was removed from a.rs:2 \
                 and one with the same name added at b.rs:2{rest}"
            );
            assert_eq!(found, [(2, detail)]);
        }
    }

    #[test]
    fn a_test_with_the_same_name_that_was_there_before_is_not_where_one_moved_to() {
        let found = found(&[("a.rs", TEST, ""), ("b.rs", TEST, TEST)]);
        assert_eq!(found, [(2, "the test adds was removed from a.rs:2".into())]);
    }
}
