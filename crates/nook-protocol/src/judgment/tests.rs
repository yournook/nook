use super::{are_known, first_cause, reason_of};
use crate::event::{Signal, SignalKind};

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
fn only_what_a_person_accepted_word_for_word_is_known() {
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
