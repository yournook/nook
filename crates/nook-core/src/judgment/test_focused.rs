//! A test or a group of tests was focused, so that the others do not run.
//!
//! The others are as they were, so comparing them shows nothing, and there can be very many.
//! So each focus is one signal, whether or not a test is seen in it. One that was there
//! before, also with another name, is none. In a file that is new it is one, because nothing
//! here tells which file it came from.

use super::Facts;
use super::event::quoted;
use crate::event::{Signal, SignalKind, Subject};

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    let mut signals = Vec::new();
    for file in facts.other_files {
        let (Ok(before), Ok(after)) = (&file.before, &file.after) else {
            continue;
        };
        for new in &after.focused {
            let mut before = before.focused.iter();
            if before.any(|old| old.name == new.name || old.code == new.code) {
                continue;
            }
            let (path, line) = (&file.path, new.line);
            let name = quoted(&new.name);
            signals.push(Signal {
                kind: SignalKind::TestFocused,
                subject: Some(Subject::File {
                    path: path.clone(),
                    line: Some(line),
                }),
                // A card has room only for the first words.
                detail: format!(
                    "only focused tests run, because {name} at {path}:{line} is focused"
                ),
            });
        }
    }
    signals
}

#[cfg(test)]
mod tests {
    use nook_test_reader::{TestFile, language_of};

    use super::super::Facts;
    use super::super::tests::facts;
    use super::detect;
    use crate::event::DiffSummary;

    /// The detail of each signal if `a_test.go` has `before` and then `after`, each after the
    /// package clause.
    fn found(before: &str, after: &str) -> Vec<String> {
        let read = |code: &str| {
            let language = language_of("a_test.go").expect("Go is known");
            language.tests_in(&format!("package a\n{code}"))
        };
        let files = [TestFile {
            path: "a_test.go".to_owned(),
            before: read(before),
            after: read(after),
        }];
        let changes = DiffSummary {
            base_commit: "ba5e".to_owned(),
            files: Vec::new(),
        };
        let signals = facts(&changes, |facts| {
            detect(&Facts {
                other_files: &files,
                ..*facts
            })
        });
        signals.into_iter().map(|signal| signal.detail).collect()
    }

    fn detail(name: &str, line: u32) -> String {
        format!("only focused tests run, because {name} at a_test.go:{line} is focused")
    }

    const PLAIN: &str = "var _ = Describe(\"Sum\", func() {\nIt(\"adds two\", func() { f() })\n\
                         It(\"fails\", func() { g() })\n})";

    #[test]
    fn a_test_or_a_group_that_is_now_focused_is_one_signal() {
        let test = PLAIN.replace("It(\"adds", "FIt(\"adds");
        assert_eq!(found(PLAIN, &test), [detail("\"Sum::adds two\"", 3)]);
        let group = PLAIN.replace("Describe", "FDescribe");
        assert_eq!(found(PLAIN, &group), [detail("Sum", 2)]);
        // The tests are in the function, which can be in another file.
        let without_a_test = "var _ = FDescribe(\"Sum\", behavesLikeASum)";
        assert_eq!(found("", without_a_test), [detail("Sum", 2)]);
    }

    #[test]
    fn a_focus_that_was_there_before_or_is_gone_is_no_signal() {
        let focused = PLAIN.replace("It(\"adds", "FIt(\"adds");
        for after in [
            PLAIN.to_owned(),
            focused.replace("f()", "h()"),
            focused.replace("adds two", "adds three"),
            focused.replace("Sum", "Total"),
            format!("// Why.\n{focused}"),
        ] {
            assert_eq!(found(&focused, &after), [""; 0], "{after}");
        }
        // Another test than before.
        let other = PLAIN.replace("It(\"fails", "FIt(\"fails");
        assert_eq!(found(&focused, &other), [detail("Sum::fails", 4)]);
    }
}
