//! An agent left a note for the user, and nobody has decided about the task since.
//!
//! The note can be wrong, as everything that an agent says. It only makes a person look,
//! and approving the task says that they have read it.

use nook_protocol::event::{Signal, SignalKind, Subject};

use super::Facts;
use crate::records::note::NOTE_LEFT;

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
mod tests;
