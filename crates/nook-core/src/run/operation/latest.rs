//! What an agent did last, for the reason of a run that its limit ended. It is kept here and not
//! read from the [log](crate::records::task_log::operations), which can have left the last ones
//! out.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use nook_protocol::operation::{Answer, Operation, OperationEnd};
use nook_protocol::text::{cut, short_line};

const MOST: usize = 3;

/// In characters, for the text of one operation.
const LONGEST: usize = 100;

#[derive(Debug)]
pub(super) struct Latest {
    worktree: PathBuf,
    /// The latest is the last.
    operations: VecDeque<Seen>,
    /// Whether the agent says at all how an operation ends. Not every kind does.
    tells_ends: bool,
}

#[derive(Debug)]
struct Seen {
    call: Option<String>,
    kind: &'static str,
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
            tells_ends: false,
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
        self.tells_ends = true;
        let mut operations = self.operations.iter_mut().rev();
        if let Some(seen) = operations.find(|seen| seen.call.as_deref() == Some(call)) {
            seen.state = State::Ended(end);
        }
    }

    /// On one line, the latest first. What the agent said stands in quotes that it cannot end, with
    /// everything escaped that could change a terminal.
    pub(super) fn describe(&self) -> Option<String> {
        let operations = self.operations.iter().rev().map(|seen| {
            let state = match seen.state {
                State::Refused => " (refused)",
                State::Ended(OperationEnd::Failed) => " (failed)",
                State::Begun if self.tells_ends => " (no end reported)",
                State::Begun | State::Ended(OperationEnd::Succeeded) => "",
            };
            format!("{} {:?}{state}", seen.kind, seen.about)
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
        let mut about = short_line(&about);
        cut(&mut about, LONGEST);
        about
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

#[cfg(test)]
mod tests;
