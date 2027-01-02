use super::{are_known, first_cause, reason_of};
use crate::event::{MovedTest, Place, Signal, SignalKind, Subject};

#[test]
fn the_first_cause_is_whole_and_the_others_are_counted() {
    let commas = "the protected file a.md changed (Specs, and more: ask, and wait)";
    for (details, says, count) in [
        (vec![commas], commas.to_owned(), 0),
        (vec![commas, "b"], format!("{commas}, and 1 more: b"), 1),
        (
            vec!["a", "b", commas],
            format!("a, and 2 more: b, {commas}"),
            2,
        ),
    ] {
        let signals = details.iter().map(|detail| Signal {
            kind: SignalKind::HighRisk,
            subject: None,
            detail: (*detail).to_owned(),
        });
        let reason = reason_of(&signals.collect::<Vec<_>>());
        assert_eq!(reason, says);
        assert_eq!(first_cause(&reason), (details[0], count));
    }
}

/// `docs/task-model.md#a-pull-request-that-has-to-be-up-to-date`
#[test]
fn only_what_a_person_accepted_is_known() {
    let signal = |kind, detail: &str| Signal {
        kind,
        subject: None,
        detail: detail.to_owned(),
    };
    let protected = signal(SignalKind::ProtectedFileChanged, "a.md changed");
    let risk = signal(SignalKind::HighRisk, "b changed");
    let known = [protected.clone(), risk.clone()];
    assert!(are_known(&[], &[]));
    assert!(are_known(std::slice::from_ref(&risk), &known));
    assert!(are_known(&known, &known));
    assert!(!are_known(&known, &[protected]));
    let other = signal(SignalKind::HighRisk, "c changed");
    assert!(!are_known(&[risk, other], &known));
    for kind in [SignalKind::GateNotPassed, SignalKind::ResultChanged] {
        let of_gate = [signal(kind, "the gate failed")];
        assert!(!are_known(&of_gate, &of_gate), "{kind:?}");
    }
}

/// `docs/task-model.md#a-pull-request-that-has-to-be-up-to-date`, "An approval stays."
#[test]
fn a_place_that_others_moved_to_another_line_is_known() {
    let skipped = |path: &str, line, test: &str| Signal {
        kind: SignalKind::TestWeakened,
        subject: Some(Subject::File {
            path: path.to_owned(),
            line: Some(line),
        }),
        detail: format!("the test {test} at {path}:{line} is now ignored"),
    };
    let known = [skipped("a.rs", 3, "adds")];
    assert!(are_known(&[skipped("a.rs", 14, "adds")], &known));
    assert!(!are_known(&[skipped("a.rs", 3, "doubles")], &known));
    assert!(!are_known(&[skipped("b.rs", 3, "adds")], &known));
    let twice = [skipped("a.rs", 14, "adds"), skipped("a.rs", 20, "adds")];
    assert!(!are_known(&twice, &known));

    let moved = |to: &str, line| Signal {
        kind: SignalKind::TestWeakened,
        subject: Some(Subject::MovedTests {
            tests: vec![MovedTest {
                name: "adds".to_owned(),
                from: Place {
                    path: "a.rs".to_owned(),
                    line,
                },
                to: Place {
                    path: to.to_owned(),
                    line: line + 1,
                },
            }],
        }),
        detail: "1 test moved to another file with the same code".to_owned(),
    };
    assert!(are_known(&[moved("b.rs", 9)], &[moved("b.rs", 1)]));
    assert!(!are_known(&[moved("c.rs", 1)], &[moved("b.rs", 1)]));
}
