//! Talking with the agent about a task that has stopped.
//!
//! A conversation is another run of the task, like a retry: an interactive agent
//! starts in the worktree of the task, on top of what is there. It differs from a
//! retry in three ways. It starts also if the task is Passed or Needs review, it
//! does not wait for a slot, because a person is waiting, and the agent is first
//! told why the task stopped instead of being asked to do it again.
//!
//! The agent gets that text as its prompt. It is written from the events of the task
//! alone, and recorded like every other prompt.

use std::fmt::Write as _;
use std::path::Path;

use crate::Error;
use crate::error::describe_exit_code;
use crate::event::{CheckOutcome, Event, RecordedEvent, Verdict};
use crate::status::{self, CheckReport, TaskDetails};
use crate::task::{Task, TaskState};

/// The most signals that the agent is told about. More would make the prompt longer
/// than it helps, and the diff shows them too.
const MAX_SIGNALS: usize = 50;

/// Fails unless the user can start a conversation about `task`: it has stopped and
/// was not cleaned.
///
/// # Errors
///
/// Returns [`Error::NoConversation`].
pub(crate) fn ensure_stopped(task: &Task) -> Result<(), Error> {
    match task.state {
        TaskState::NeedsReview | TaskState::Passed | TaskState::Failed | TaskState::Error => Ok(()),
        state => Err(Error::NoConversation { id: task.id, state }),
    }
}

/// What the agent is told at the start of the conversation that `events` end in, or
/// `None` if they end in another run. `task` is the task that they belong to, and
/// `logs` its log directory.
pub(crate) fn opening(task: &Task, logs: &Path, events: &[RecordedEvent]) -> Option<String> {
    let start = events.iter().rposition(
        |recorded| matches!(&recorded.event, Event::StateChanged(change) if change.starts_run()),
    )?;
    let (before, rest) = events.split_at(start);
    let from = match &rest[0].event {
        Event::StateChanged(change) if change.starts_conversation() => change.from,
        _ => return None,
    };
    let reason = before
        .iter()
        .rev()
        .find_map(|recorded| match &recorded.event {
            Event::StateChanged(change) => Some(change.reason.clone()),
            _ => None,
        });
    let stopped = Task {
        state: from,
        reason: reason.unwrap_or_default(),
        ..task.clone()
    };
    Some(describe(&status::describe(stopped, logs, before.to_vec())))
}

/// Says what there is to know about the stopped task of `details`.
fn describe(details: &TaskDetails) -> String {
    let task = &details.task;
    let mut text = format!(
        "The user wants to talk with you about task {}, which has stopped. An agent worked on it \
         before you, in this worktree and on the branch {}. What it changed is still here.\n\n\
         Read the following and look at the changes. Then wait for the user. Change nothing until \
         they ask for it. When the conversation ends, Nook commits what you changed and runs the \
         gates again.\n",
        task.id, task.branch
    );
    let mut part = |heading: &str, body: &str| {
        let _ = write!(text, "\n## {heading}\n\n{}\n", body.trim_end());
    };

    let state = task.state.as_str().replace('_', " ");
    part(
        "Where the task stands",
        &format!("{state}: {}", task.reason),
    );
    if let Some(diff) = &details.diff {
        part(
            "The changes",
            &format!(
                "{} changed since commit {}.",
                match diff.files.len() {
                    1 => "1 file".to_owned(),
                    count => format!("{count} files"),
                },
                diff.base_commit
            ),
        );
    }
    let first = details.agent_runs.first();
    let first = first.and_then(|run| run.prompt.as_deref());
    if let Some(first) = first {
        part("What the user asked for", first);
    }
    if let Some(last) = details
        .prompt
        .as_deref()
        .filter(|last| Some(*last) != first)
    {
        part("What the user asked for in the last run", last);
    }
    let failed: Vec<String> = details
        .checks
        .iter()
        .filter(|check| check.run == details.runs)
        .filter(|check| check.result.outcome != CheckOutcome::Passed)
        .map(|check| gate(details, check))
        .collect();
    if !failed.is_empty() {
        part("Gates that did not pass", &failed.join("\n"));
    }
    if !details.signals.is_empty() {
        let signals = details.signals.iter().take(MAX_SIGNALS);
        let mut lines: Vec<String> = signals.map(|found| format!("- {}", found.detail)).collect();
        if let Some(more @ 1..) = details.signals.len().checked_sub(MAX_SIGNALS) {
            lines.push(format!("- and {more} more"));
        }
        part("What a person has to look at", &lines.join("\n"));
    }
    match details.decision.as_ref().map(|decision| &decision.verdict) {
        Some(Verdict::Rejected { reason }) => part("Why the user rejected it", reason),
        Some(Verdict::Approved { reason }) => part(
            "What the user decided",
            &reason.as_ref().map_or_else(
                || "The user approved it.".to_owned(),
                |reason| format!("The user approved it: {reason}"),
            ),
        ),
        None => {}
    }
    text
}

/// How a gate that did not pass ended, and where its output is.
fn gate(details: &TaskDetails, check: &CheckReport) -> String {
    let result = &check.result;
    let how = match result.outcome {
        CheckOutcome::TimedOut => "timed out".to_owned(),
        CheckOutcome::Passed | CheckOutcome::Failed => describe_exit_code(result.exit_code),
    };
    let mut line = format!("- {} {how}", result.name);
    if let Some(log) = details.logs.iter().find(|log| log.step == check.step) {
        let (stdout, stderr) = (log.stdout.display(), log.stderr.display());
        let _ = write!(line, ". Its output is in {stdout} and {stderr}");
    }
    line
}
