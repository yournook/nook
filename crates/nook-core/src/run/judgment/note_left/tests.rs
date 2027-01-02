use nook_protocol::event::{AgentNote, DiffSummary, Signal, SignalKind, Subject};

use super::super::tests::facts;
use super::detect;
use crate::run::judgment::Facts;

#[test]
fn every_unread_note_is_a_signal_in_one_line() {
    let note = |text: &str| AgentNote {
        text: text.to_owned(),
        is_cut: false,
        is_complete: true,
    };
    let notes = [(1, note("a\nb")), (3, note("c"))];
    let changes = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: Vec::new(),
        skips_ci: Some(false),
    };
    let found = facts(&changes, |facts| {
        detect(&Facts {
            notes: &notes,
            ..*facts
        })
    });

    let signal = |run, detail: &str| Signal {
        kind: SignalKind::NoteLeft,
        subject: Some(Subject::Note { run }),
        detail: detail.to_owned(),
    };
    assert_eq!(
        found,
        [
            signal(1, "the agent left a note: a"),
            signal(3, "the agent left a note: c")
        ]
    );
}
