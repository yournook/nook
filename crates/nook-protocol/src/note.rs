//! What an agent that nobody talks to tells the user.

use serde::{Deserialize, Serialize};

use crate::event::AgentNote;

pub mod event;

/// The most characters of a note that stand for it in one line.
const LINE_LIMIT: usize = 120;

/// What an agent that nobody talks to is told after its prompt. It names the form within
/// a line, so that an agent that prints its prompt leaves no note with it.
pub const FORM: &str = "Nook, which started you, adds this: nobody can answer you while you work. \
    If you found something outside this task that a person has to deal with, or could not make a \
    decision that is theirs, end your last message with a note: a line with <nook-note>, then \
    what they have to know, then a line with </nook-note>. A report of what you did is no note. \
    Most tasks need none, so leave it out then.";

/// What the detail of the signal says before the first line of the note. A card says it
/// shorter.
pub const NOTE_LEFT: &str = "the agent left a note: ";

/// The last message of an agent, without control characters other than line breaks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastMessage {
    /// The text, which is never blank.
    pub text: String,
    /// Whether the agent printed more before it, which only its log has.
    pub is_cut: bool,
}

impl AgentNote {
    /// The first line of the note that is not blank, cut if it is long.
    #[must_use]
    pub fn first_line(&self) -> String {
        let mut lines = self.text.lines().map(str::trim);
        let line = lines.find(|line| !line.is_empty()).unwrap_or_default();
        match line.char_indices().nth(LINE_LIMIT) {
            Some((end, _)) => format!("{}…", line[..end].trim_end()),
            None => line.to_owned(),
        }
    }

    /// What a reader of the note has to know about it, if it is not the whole note or may
    /// be something else.
    #[must_use]
    pub fn caveat(&self) -> Option<String> {
        const GUESS: &str = "its beginning or end is not marked, so this is a guess";
        const CUT: &str = "cut here, the last message has more";
        match (self.is_complete, self.is_cut) {
            (true, false) => None,
            (true, true) => Some(CUT.to_owned()),
            (false, false) => Some(GUESS.to_owned()),
            (false, true) => Some(format!("{GUESS}, and it is {CUT}")),
        }
    }
}

#[cfg(test)]
mod tests;
