//! What an agent did last, for the reason of a run that its limit ended. It is kept here and not
//! read from the [log](crate::records::task_log::operations), which can have left the last ones
//! out.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use nook_protocol::operation::{Answer, Operation, OperationEnd};
use nook_protocol::text::{is_invisible, short_line};

const MOST: usize = 3;

/// In characters, for the text of one operation with what is escaped in it.
const LONGEST: usize = 100;

#[derive(Debug)]
pub(super) struct Latest {
    worktree: PathBuf,
    /// The latest is the last.
    operations: VecDeque<Seen>,
}

#[derive(Debug)]
struct Seen {
    call: Option<String>,
    kind: &'static str,
    /// In its quotes.
    about: String,
    state: State,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Refused,
    Begun,
    Ended(OperationEnd),
}

impl Latest {
    pub(super) fn new(worktree: &Path) -> Self {
        Self {
            worktree: worktree.to_owned(),
            operations: VecDeque::with_capacity(MOST),
        }
    }

    pub(super) fn add(&mut self, call: Option<String>, operation: &Operation, answer: &Answer) {
        let (kind, _) = operation.describe();
        if self.operations.len() == MOST {
            self.operations.pop_front();
        }
        self.operations.push_back(Seen {
            call,
            kind,
            about: self.about(operation),
            state: match answer {
                Answer::Allow => State::Begun,
                Answer::Refuse(_) => State::Refused,
            },
        });
    }

    pub(super) fn ended(&mut self, call: &str, end: OperationEnd) {
        let mut operations = self.operations.iter_mut().rev();
        if let Some(seen) = operations.find(|seen| seen.call.as_deref() == Some(call)) {
            seen.state = State::Ended(end);
        }
    }

    /// On one line, the latest first. `tells_ends` is that of the [`Hook`](nook_agent::Hook).
    pub(super) fn describe(&self, tells_ends: bool) -> Option<String> {
        let operations = self.operations.iter().rev().map(|seen| {
            let state = match seen.state {
                State::Refused => " (refused)",
                State::Ended(OperationEnd::Failed) => " (failed)",
                State::Begun if tells_ends => " (no end reported)",
                State::Begun | State::Ended(OperationEnd::Succeeded) => "",
            };
            format!("{} {}{state}", seen.kind, seen.about)
        });
        let operations: Vec<_> = operations.collect();
        (!operations.is_empty()).then(|| operations.join(", "))
    }

    fn about(&self, operation: &Operation) -> String {
        let (_, about) = match operation {
            Operation::Edit { paths } => Operation::Edit {
                paths: paths.iter().map(|path| self.short(path)).collect(),
            }
            .describe(),
            Operation::Read { path } => Operation::Read {
                path: self.short(path),
            }
            .describe(),
            other => other.describe(),
        };
        quoted(&short_line(&about))
    }

    /// A path in the worktree is seen from there.
    fn short(&self, path: &str) -> String {
        let inside = Path::new(path).strip_prefix(&self.worktree);
        match inside {
            Ok(inside) if !inside.as_os_str().is_empty() => inside.display().to_string(),
            _ => path.to_owned(),
        }
    }
}

/// The agent wrote `text`, so it can neither end the quotes nor change the terminal, and what nobody
/// would see is written out.
fn quoted(text: &str) -> String {
    let mut quoted = "\"".to_owned();
    let mut length = 0;
    for char in text.chars() {
        let shown = match char {
            '"' | '\\' => format!("\\{char}"),
            char if char.is_control() || is_invisible(char) => char.escape_unicode().to_string(),
            char => char.to_string(),
        };
        length += shown.chars().count();
        if length > LONGEST {
            quoted.push('…');
            break;
        }
        quoted.push_str(&shown);
    }
    quoted + "\""
}

#[cfg(test)]
mod tests;
