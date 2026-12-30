use super::{first_cause, reason_of};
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
