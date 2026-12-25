//! An agent left a note for the user, and nobody has decided about the task since.
//!
//! The note can be wrong, as everything that an agent says. It only makes a person look,
//! and approving the task says that they have read it.

use super::Facts;
use crate::event::{Signal, SignalKind, Subject};
use crate::note::NOTE_LEFT;

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    facts
        .notes
        .iter()
        .map(|(run, note)| Signal {
            kind: SignalKind::NoteLeft,
            subject: Some(Subject::Note { run: *run }),
            detail: format!("{NOTE_LEFT}{}", note.first_line()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::facts;
    use super::detect;
    use crate::event::{AgentNote, DiffSummary, Signal, SignalKind, Subject};
    use crate::judgment::Facts;

    #[test]
    fn every_unread_note_is_a_signal_in_one_line() {
        let note = |text: &str| AgentNote {
            text: text.to_owned(),
            is_cut: false,
            is_complete: true,
            before_sent_back: false,
        };
        let notes = [(1, note("a\nb")), (3, note("c"))];
        let changes = DiffSummary {
            base_commit: "ba5e".to_owned(),
            files: Vec::new(),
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
}
