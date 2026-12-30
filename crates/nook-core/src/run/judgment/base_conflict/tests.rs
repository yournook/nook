use nook_protocol::event::{DiffSummary, Signal, SignalKind};

use super::super::tests::facts;
use super::detect;
use crate::run::earlier::event::UpdateConflict;
use crate::run::earlier::event::samples::sample_base_conflict;
use crate::run::judgment::Facts;

/// docs/status-json/judgment.md
#[test]
fn a_conflict_with_the_base_branch_is_a_signal_that_names_the_branch_the_files_and_the_agent() {
    let changes = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: Vec::new(),
    };
    let mut conflict = sample_base_conflict();
    conflict.files.push("src/main.rs".to_owned());
    let not_asked = UpdateConflict {
        not_asked: Some("its conversation is gone".to_owned()),
        ..conflict.clone()
    };
    let merged = UpdateConflict {
        left_in: Some("c0ffee".to_owned()),
        ..conflict.clone()
    };
    let conflicts = "the last changes of main conflict in src/lib.rs, src/main.rs";
    let is_there = "the last changes of main are merged, but not solved in src/lib.rs, src/main.rs";
    let in_vain = "; Nook asked its agent once, and that did not solve it";
    let gone = "; its agent could not be asked to solve that: its conversation is gone";
    for (base_conflict, asked_to_solve, expected) in [
        (None, false, None),
        (None, true, None),
        (Some(&conflict), false, Some([conflicts, ""])),
        (Some(&conflict), true, Some([conflicts, in_vain])),
        (Some(&not_asked), false, Some([conflicts, gone])),
        (Some(&merged), true, Some([is_there, in_vain])),
        // A person looks at it after a later run.
        (Some(&merged), false, Some([is_there, ""])),
    ] {
        let found = facts(&changes, |facts| {
            detect(&Facts {
                base_conflict,
                asked_to_solve,
                ..*facts
            })
        });
        let expected = expected.map(|detail| Signal {
            kind: SignalKind::BaseConflict,
            subject: None,
            detail: detail.concat(),
        });
        assert_eq!(found, Vec::from_iter(expected));
    }
}
