use super::super::tests::facts;
use super::detect;
use crate::event::{DiffSummary, Signal, SignalKind};
use crate::judgment::Facts;
use crate::reach::event::samples::sample_changed;

#[test]
fn every_clone_that_changed_is_a_signal_that_names_it_and_the_run() {
    let [changed, unknown] = &sample_changed()[..] else {
        panic!("there are two")
    };
    let others_changed = [(1, changed.clone()), (3, unknown.clone())];
    let nothing = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: Vec::new(),
    };
    let found = facts(&nothing, |facts| {
        detect(&Facts {
            others_changed: &others_changed,
            ..*facts
        })
    });

    let signal = |detail: String| Signal {
        kind: SignalKind::OtherRepositoryChanged,
        subject: None,
        detail,
    };
    assert_eq!(
        found,
        [signal(changed.describe(1)), signal(unknown.describe(3))]
    );
}
