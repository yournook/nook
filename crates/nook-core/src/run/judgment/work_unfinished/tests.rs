use nook_protocol::event::{DiffSummary, Signal, SignalKind, Subject};

use super::super::tests::facts;
use super::detect;
use crate::run::judgment::Facts;

#[test]
fn work_that_nobody_called_done_after_its_time_was_nearly_over_is_a_signal() {
    let changes = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: Vec::new(),
        skips_ci: Some(false),
    };
    let found = |unfinished| {
        facts(&changes, |facts| {
            detect(&Facts {
                unfinished,
                ..*facts
            })
        })
    };
    assert_eq!(found(None), []);
    let detail = "the agent of run 2 was told that its time was nearly over, and ended without \
                  saying that everything is done";
    let signal = Signal {
        kind: SignalKind::WorkUnfinished,
        subject: Some(Subject::Agent { run: 2 }),
        detail: detail.to_owned(),
    };
    assert_eq!(found(Some(2)), [signal]);
}
