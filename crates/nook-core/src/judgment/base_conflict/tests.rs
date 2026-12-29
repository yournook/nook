use super::super::tests::facts;
use super::detect;
use crate::earlier::event::samples::sample_base_conflict;
use crate::event::{DiffSummary, Signal, SignalKind};
use crate::judgment::Facts;

#[test]
fn a_conflict_with_the_base_branch_is_a_signal_that_names_the_branch_and_the_files() {
    let changes = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: Vec::new(),
    };
    let mut conflict = sample_base_conflict();
    conflict.files.push("src/main.rs".to_owned());
    for (base_conflict, expected) in [
        (None, vec![]),
        (
            Some(&conflict),
            vec![Signal {
                kind: SignalKind::BaseConflict,
                subject: None,
                detail: "the last changes of main conflict in src/lib.rs, src/main.rs".to_owned(),
            }],
        ),
    ] {
        let found = facts(&changes, |facts| {
            detect(&Facts {
                base_conflict,
                ..*facts
            })
        });
        assert_eq!(found, expected);
    }
}
