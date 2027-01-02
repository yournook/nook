//! What was said, one row below the other.

use nook_protocol::chat::{CallEnd, Done, EntryKind};
use nook_protocol::operation::Operation;
use nook_words::say;

use super::markdown::{Block, blocks};
use crate::clean::{everything, lines, one_line};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Person {
        text: String,
    },
    Agent {
        blocks: Vec<Block>,
    },
    /// Closed, it is one line. Opened, there is one for each step.
    Did {
        says: String,
        steps: Vec<Step>,
    },
    Answered {
        question: String,
        answer: String,
    },
    Planned {
        says: &'static str,
        blocks: Vec<Block>,
    },
    NotShown {
        says: &'static str,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// What it was about, such as the command.
    pub text: String,
    /// What became of it, if that is not what one expects.
    pub says: Option<&'static str>,
}

impl Row {
    pub(super) fn of(what: EntryKind) -> Self {
        match what {
            EntryKind::Person { text } => Self::Person { text: lines(&text) },
            EntryKind::Agent { text } => Self::Agent {
                blocks: blocks(&text),
            },
            EntryKind::Did { operations } => Self::Did {
                says: says(&operations),
                steps: operations.iter().map(Step::of).collect(),
            },
            EntryKind::Answered { question, answer } => Self::Answered {
                question: everything(&question),
                answer: match answer {
                    Some(answer) => everything(&answer),
                    None => say!("Not answered").to_owned(),
                },
            },
            EntryKind::Planned { text, is_approved } => Self::Planned {
                says: if is_approved {
                    say!("Plan, approved")
                } else {
                    say!("Plan, not approved")
                },
                blocks: blocks(&text),
            },
            EntryKind::NotShown => Self::NotShown {
                says: say!("Something is not shown here"),
            },
        }
    }
}

impl Step {
    fn of(done: &Done) -> Self {
        Self {
            text: one_line(&done.operation.describe().1),
            says: match done.end {
                Some(CallEnd::Succeeded) => None,
                Some(CallEnd::Failed) => Some(say!("It failed")),
                Some(CallEnd::Refused) => Some(say!("Not allowed")),
                None => Some(say!("Not finished")),
            },
        }
    }
}

/// Such as `2 files read · 1 command`.
fn says(all: &[Done]) -> String {
    let count = |is_one: fn(&Done) -> bool| all.iter().filter(|done| is_one(done)).count();
    let reads = count(|it| matches!(it.operation, Operation::Read { .. }));
    let edits = count(|it| matches!(it.operation, Operation::Edit { .. }));
    let commands = count(|it| matches!(it.operation, Operation::Command { .. }));
    let pages = count(|it| matches!(it.operation, Operation::Web { .. }));
    let agents = count(|it| matches!(it.operation, Operation::Subagent { .. }));
    let tools = all.len() - reads - edits - commands - pages - agents;
    let failed = count(|it| it.end == Some(CallEnd::Failed));
    let refused = count(|it| it.end == Some(CallEnd::Refused));
    let parts = [
        (
            reads,
            say!(one "{count} file read", many "{count} files read", count = reads),
        ),
        (
            edits,
            say!(one "{count} change", many "{count} changes", count = edits),
        ),
        (
            commands,
            say!(one "{count} command", many "{count} commands", count = commands),
        ),
        (
            pages,
            say!(one "{count} web page", many "{count} web pages", count = pages),
        ),
        (
            agents,
            say!(one "{count} subagent", many "{count} subagents", count = agents),
        ),
        (
            tools,
            say!(one "{count} tool", many "{count} tools", count = tools),
        ),
        (
            failed,
            say!(one "{count} failed", many "{count} failed", count = failed),
        ),
        (
            refused,
            say!(one "{count} not allowed", many "{count} not allowed", count = refused),
        ),
    ];
    let said = parts.into_iter().filter(|(count, _)| *count > 0);
    said.map(|(_, says)| says).collect::<Vec<_>>().join(" · ")
}
