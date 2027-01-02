//! What a person wrote on a line of the changes of a task. The notes that are not settled go along
//! with the next rejection, see `docs/task-model.md#notes-on-lines`.

use serde::{Deserialize, Serialize};

use crate::task::Task;

pub mod event;

/// The notes of a task that are not settled have at most this many bytes, with their lines. An agent
/// gets its prompt as an argument, and Linux allows 128 KiB for one.
pub const MOST_BYTES: usize = 60 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// A line that the task removed, with its number from before.
    Old,
    New,
}

/// A line of a file in one of the two commits that are compared.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct LinePlace {
    /// Relative to the repository root.
    pub path: String,
    /// From 1.
    pub line: u32,
    pub side: Side,
}

/// Nothing in it is cleaned for a terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineNote {
    /// That of the event that made it. It stays when the text changes.
    pub number: u64,
    #[serde(flatten)]
    pub place: LinePlace,
    /// What the line says.
    pub code: String,
    /// The commit that has the line: for [`Side::Old`], the one that the changes are compared with.
    pub commit: String,
    /// In which run of the task it was written last, as in [`Task::runs`].
    pub run: u32,
    pub text: String,
    pub is_settled: bool,
    /// The changes of now do not have the line. The place and the commit are those where it was
    /// last.
    pub is_gone: bool,
}

impl LineNote {
    /// What the agent gets. Its first line begins with `path:line`.
    fn for_agent(&self) -> String {
        let LinePlace { path, line, side } = &self.place;
        let removed = match side {
            Side::Old => " (removed)",
            Side::New => "",
        };
        // So that a note of several lines does not look like several notes.
        let text = self.text.lines().collect::<Vec<_>>().join("\n  ");
        let gone = if self.is_gone {
            format!(
                "\n  (on an earlier version of the line: {})",
                self.code.trim()
            )
        } else {
            String::new()
        };
        format!("{path}:{line}{removed}  {text}{gone}")
    }
}

impl Task {
    /// Those that are not settled, in the order of the files.
    #[must_use]
    pub fn open_notes(&self) -> Vec<&LineNote> {
        let notes = self.line_notes.iter().filter(|note| !note.is_settled);
        let mut notes: Vec<_> = notes.collect();
        notes.sort_by_key(|note| &note.place);
        notes
    }

    /// Those that were written since the last run ended. The person has something to say about what
    /// they look at now.
    #[must_use]
    pub fn new_notes(&self) -> usize {
        let open = self.open_notes().into_iter();
        open.filter(|note| note.run == self.runs).count()
    }

    /// The note on a line that the changes have now.
    #[must_use]
    pub fn note_on(&self, place: &LinePlace) -> Option<&LineNote> {
        let mut notes = self.line_notes.iter();
        notes.find(|note| !note.is_gone && !note.is_settled && note.place == *place)
    }

    /// Why the task is rejected: the notes that are not settled, a line `path:line  note` for each,
    /// and then the `reason`. Empty if there is neither.
    #[must_use]
    pub fn why_rejected(&self, reason: &str) -> String {
        let notes = self.open_notes();
        let notes: Vec<_> = { notes.iter() }.map(|note| note.for_agent()).collect();
        let notes = notes.join("\n");
        let parts = [notes.as_str(), reason.trim()].into_iter();
        let parts: Vec<_> = parts.filter(|part| !part.is_empty()).collect();
        parts.join("\n\n")
    }
}

#[cfg(test)]
mod tests;
