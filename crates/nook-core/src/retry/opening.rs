//! What the agent of an automatic retry is told.
//!
//! Nobody wrote anything for such a run, so Nook says why the task stopped and what to do about
//! it. That is recorded as what the agent got, and never as something that the user asked for.

use std::path::Path;

use crate::config::Failure;
use crate::conversation::{self, BeforeRun};
use crate::event::{Event, RecordedEvent, StateChanged};
use crate::fix::comment_cut_at;
use crate::prompt::LONGEST_TEXT;
use crate::prompt::parts::GATES;
use crate::requests::Requests;
use crate::task::Task;

use super::output::FailedGates;

/// How long a text is at most, unless what was asked for and the names of the gates are longer: the
/// output of the gates gets only what they leave. The text is one argument of a program, and
/// Linux allows 128 KiB for one. The rest is for what the settings of the agent and Nook put
/// around it.
pub(crate) const TEXT_LIMIT: usize = 96 * 1024;

/// The two texts for an automatic retry.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Opening {
    /// For an agent that goes on in its last conversation, and remembers what it was asked.
    pub(crate) goes_on: String,
    /// For one that knows nothing about the task.
    pub(crate) starts_anew: String,
}

/// What the agent is told in the automatic retry that `events` end in, or in the resume after a
/// limit. `None` if they end in another run. `task` is the task that they belong to, and `logs` its
/// log directory.
pub(crate) fn opening(task: &Task, logs: &Path, events: &[RecordedEvent]) -> Option<Opening> {
    let BeforeRun {
        start,
        stands,
        failure,
        details,
        undelivered,
    } = conversation::at_start(task, logs, events, StateChanged::is_by_nook)?;
    let stands = ("Where the task stands", stands);
    let gates = FailedGates::read(&details);
    let undelivered = undelivered.into_iter();
    let since = undelivered.map(|asked| ("What the user asked for since you stopped", asked));

    let requests = Requests::of(&details.asked);
    let parts = requests.parts().into_iter();
    let mut asked: Vec<_> = parts.map(|(name, text)| (name, text.to_owned())).collect();
    // Nook wrote most of a fix, so it is no request.
    // To solve a conflict before the gates is only the last step of the run that had it, so it does not
    // hide what that one was to fix.
    let of_a_conflict = |prompt: &str| {
        events.iter().any(|recorded| match &recorded.event {
            Event::StateChanged(change) if change.asks_to_solve() => {
                let asked = change.retry.as_ref().and_then(|it| it.prompt.as_deref());
                asked == Some(prompt)
            }
            _ => false,
        })
    };
    let last = { details.agent_runs.iter().rev() }
        .find(|run| run.prompt.as_deref().is_some_and(|it| !of_a_conflict(it)));
    if let Some(fix) = last.filter(|run| !run.fix.is_empty()) {
        let prompt = fix.prompt.as_deref().unwrap_or_default();
        // It has the same requests in it. What the user added to it is at its end.
        let room = LONGEST_TEXT.saturating_sub(asked.iter().map(|(_, text)| text.len()).sum());
        asked.push(("What the agent was asked to fix last", end_of(prompt, room)));
    }

    let (id, branch) = (task.id, &task.branch);
    // The agent would otherwise look for what it did wrong, or fear that the limit still holds.
    let at_limit = start.limit_step.is_some();
    let (resumed, retried, to_do) = if at_limit {
        (
            "had stopped at a usage limit. That is over now, so Nook resumes it by itself, and \
             nobody has looked at it",
            format!(
                "Nook retries task {id} by itself, because it had stopped at a usage limit, which \
                 is over now, and nobody has looked at it"
            ),
            // The last run can be a resume that never came to its agent.
            "A usage limit stopped the work before it was done. Look at what is there and finish \
             it.",
        )
    } else if was_taken_over(events) {
        (
            "had stopped. The user wants you to go on now",
            format!("The user runs task {id} again, because it stopped"),
            what_to_do(failure),
        )
    } else {
        (
            "had stopped. Nook retries it by itself, and nobody has looked at it",
            format!(
                "Nook retries task {id} by itself, because it stopped, and nobody has looked at it"
            ),
            what_to_do(failure),
        )
    };
    let goes_on = format!(
        "You go on with task {id}, which {resumed}. What you changed is still here, in this \
         worktree and on the branch {branch}.\n"
    );
    let starts_anew = format!(
        "{retried}. An agent worked on it before you, in this worktree and on the branch {branch}. \
         What it changed is still here.\n"
    );
    let now = format!("\n## What to do now\n\n{to_do}");
    let whole = |before: String, after: String| {
        let after = after + &now;
        let gates = gates.as_ref().map_or_default(|gates| {
            let around = part(GATES, "").len();
            let rest = before.len() + around + after.len();
            let failed = gates.text(TEXT_LIMIT.saturating_sub(rest));
            part(GATES, &failed)
        });
        before + &gates + &after
    };
    asked.push(stands.clone());
    Some(Opening {
        goes_on: whole(goes_on + &parts_of([stands]), parts_of(since)),
        starts_anew: whole(starts_anew + &parts_of(asked), String::new()),
    })
}

/// Whether a person made the run that `events` end in theirs while it waited in the queue.
fn was_taken_over(events: &[RecordedEvent]) -> bool {
    let mut newest = events.iter().rev().map(|recorded| &recorded.event);
    let last = newest.find(|event| match event {
        Event::RetryTakenOver(_) => true,
        Event::StateChanged(change) => change.starts_run(),
        _ => false,
    });
    matches!(last, Some(Event::RetryTakenOver(_)))
}

/// `text`, or only its end if it has more than `room` bytes. A comment from GitHub at the end is
/// there as a whole, or only who wrote it and where.
fn end_of(text: &str, room: usize) -> String {
    let Some(cut) = text.len().checked_sub(room).filter(|cut| *cut > 0) else {
        return text.to_owned();
    };
    if let Some(comment) = comment_cut_at(text, cut) {
        return format!("It was too long to repeat, with the comment at its end. {comment}");
    }
    let start = (cut..text.len()).find(|&at| text.is_char_boundary(at));
    let end = start.map_or("", |start| &text[start..]);
    format!("It was too long to repeat. This is its end:\n\n{end}")
}

fn parts_of(parts: impl IntoIterator<Item = (&'static str, String)>) -> String {
    let parts = parts.into_iter();
    parts.map(|(heading, body)| part(heading, &body)).collect()
}

fn part(heading: &str, body: &str) -> String {
    format!("\n## {heading}\n\n{}\n", body.trim_end())
}

fn what_to_do(failure: Option<Failure>) -> &'static str {
    match failure {
        Some(Failure::Check) => {
            "Find out why the gates did not pass, and fix the cause. Do not weaken a gate or a \
             test to make it pass. Nook runs the gates again when you are done."
        }
        Some(Failure::Timeout) => {
            "The last run ran out of time. Look at what is there and finish the work. This run \
             has a limit too, so leave out what takes long and is not needed."
        }
        Some(Failure::Agent) | None => {
            "The last run failed before the work was done. Look at what is there and finish it."
        }
    }
}

#[cfg(test)]
mod tests;
