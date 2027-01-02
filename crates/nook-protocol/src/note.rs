//! What an agent that nobody talks to tells the user.

use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::event::AgentNote;

pub mod event;

/// In characters.
const LINE_LIMIT: usize = 120;

/// It names the form within a line, so that an agent that prints its prompt leaves no note with it.
pub const FORM: &str = "nook, which started you, adds this: nobody can answer you while you work. \
    If you found something outside this task that a person has to deal with, or could not make a \
    decision that is theirs, end your last message with a note: a line with <nook-note>, then \
    what they have to know, then a line with </nook-note>. A report of what you did is no note. \
    Most tasks need none, so leave it out then.";

/// Alone on the last line of the last message, it says that everything of the task is done. Like the
/// form of a note, it is named only within a line in what an agent is told.
pub const DONE: &str = "<nook-done/>";

/// Follows [`FORM`] if an agent ended only because its time was nearly over, and nobody knows
/// whether everything is done.
pub const ASKS_WHETHER_DONE: &str = "An agent that worked on this task before was told that its \
    time was nearly over, and ended without saying that everything is done. So look at what is \
    missing, and finish it. If nothing is missing in the end, or nothing was, end your last \
    message, after a note if you leave one, with a line that has only <nook-done/>. Without that \
    line, nook takes the work as unfinished.";

/// The first line of the note follows. A card says it shorter.
pub const NOTE_LEFT: &str = "the agent left a note: ";

/// Without control characters other than line breaks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastMessage {
    /// This is never blank.
    pub text: String,
    /// Only the log has what the agent printed before it.
    pub is_cut: bool,
}

impl AgentNote {
    /// This is cut if it is long.
    #[must_use]
    pub fn first_line(&self) -> String {
        let mut lines = self.text.lines().map(str::trim);
        let line = lines.find(|line| !line.is_empty()).unwrap_or_default();
        match line.char_indices().nth(LINE_LIMIT) {
            Some((end, _)) => format!("{}…", line[..end].trim_end()),
            None => line.to_owned(),
        }
    }

    /// This is there if it is not the whole note or may be something else.
    #[must_use]
    pub fn caveat(&self) -> Option<String> {
        let caveat = match (self.is_complete, self.is_cut) {
            (true, false) => return None,
            (true, true) => say!("cut here, the last message has more"),
            (false, false) => say!("its beginning or end is not marked, so this is a guess"),
            (false, true) => say!(
                "its beginning or end is not marked, so this is a guess, and it is cut here, the \
                 last message has more"
            ),
        };
        Some(caveat.to_owned())
    }
}

#[cfg(test)]
mod tests;
