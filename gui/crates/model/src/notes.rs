//! The notes of a person on lines of the changes. The daemon keeps them, see
//! `docs/task-model.md#notes-on-lines`.

pub use nook_protocol::line_note::{LineNote, LinePlace, Side};
use nook_protocol::task::Task;

use crate::diff::Line;

impl Line {
    /// Where a note on this line is.
    #[must_use]
    pub fn place(&self) -> Option<(Side, u32)> {
        let new = self.new.map(|line| (Side::New, line));
        new.or_else(|| self.old.map(|line| (Side::Old, line)))
    }
}

/// How many notes on the file are not settled.
#[must_use]
pub fn count_in(task: &Task, path: &str) -> usize {
    let notes = task.open_notes().into_iter();
    notes.filter(|note| note.place.path == path).count()
}
