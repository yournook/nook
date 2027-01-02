//! What is asked before a person holds a task back from a merge by Nook, or lets Nook go on, and what
//! is said once that is done. The names of the keys are up to the interface.

use nook_protocol::pull_request::{HoldChange, MergeHold, Merger, WhyKind};
use nook_protocol::status::TaskReport;
use nook_protocol::task::{Task, TaskId};
use nook_words::{say, sentence};

use crate::text::one_line;

#[must_use]
pub fn title(change: HoldChange, task: TaskId) -> String {
    match change {
        HoldChange::Hold => say!("Keep nook from merging task {task} by itself?", task),
        HoldChange::Release => say!("Let nook merge task {task} by itself?", task),
    }
}

/// What to say before a hold that cannot keep GitHub from the merge.
#[must_use]
pub fn too_late(task: &Task) -> Option<&'static str> {
    match task.if_held_now().kind {
        WhyKind::HeldInQueue => Some(say!(
            "The merge queue has it already and may still merge it. Only GitHub can take it out."
        )),
        WhyKind::HeldTooLate => Some(say!(
            "nook has sent the merge already, so GitHub may still merge it."
        )),
        _ => None,
    }
}

#[must_use]
pub fn before_release() -> &'static str {
    say!("It waits for you because:")
}

/// A release ends all of `holds`, so each is named, and none may be cut.
#[must_use]
pub fn reasons(holds: &[MergeHold]) -> Vec<String> {
    let why = holds.iter().map(|hold| {
        let why = one_line(&hold.why().to_string());
        format!("· {}", sentence(&why))
    });
    why.collect()
}

#[must_use]
pub fn after_release() -> &'static str {
    say!(
        "Look at the changes first. nook merges it then, once everything on GitHub has passed, and asks nobody again."
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub text: String,
    /// The person can merge it now, or let Nook do it again.
    pub waits_for_you: bool,
}

/// Once it is done. `task` is the answer of the daemon.
#[must_use]
pub fn said(change: HoldChange, task: &TaskReport) -> Said {
    let id = task.id;
    let merger = task.merge.merger.as_ref();
    let now = merger.map(|merger| sentence(&one_line(&merger.to_string())));
    let now = now.unwrap_or_else(|| say!("The settings let nook merge nothing").to_owned());
    let is_too_late = merger.is_some_and(Merger::is_held_too_late);
    let holds_still = !task.merge.holds.is_empty();
    let can_release = merger.is_some_and(|merger| merger.can == Some(HoldChange::Release));
    let text = match change {
        HoldChange::Release if holds_still => {
            say!("Something new holds task {id} back by now. {now}.", id, now)
        }
        HoldChange::Release => say!("Nothing holds task {id} back now. {now}.", id, now),
        HoldChange::Hold if is_too_late => say!("Held task {id} back. {now}.", id, now),
        HoldChange::Hold => say!("nook does not merge task {id} by itself.", id),
    };
    Said {
        text,
        waits_for_you: (change == HoldChange::Hold || can_release) && !is_too_late,
    }
}

/// Why neither is possible now.
#[must_use]
pub fn why_not(task: &Task) -> String {
    match task.merger() {
        Some(merger) => format!("{}.", sentence(&one_line(&merger.to_string()))),
        None => of_settings(task),
    }
}

/// The settings count as the last run has read them.
fn of_settings(task: &Task) -> String {
    let id = task.id;
    if task.state.is_closed() {
        let state = task.state.words();
        say!("Task {id} is {state}, so it cannot be merged.", id, state)
    } else if task.is_merge_turned_off() {
        say!(
            "The settings do not ask nook to merge task {id} by itself.",
            id
        )
    } else if task.state.is_pending() && task.settings_to_merge_with().is_none() {
        say!(
            "Task {id} has not started yet, and nook reads only then whether it merges it.",
            id
        )
    } else {
        say!(
            "When task {id} last started, the settings did not let nook merge it. Its next run reads them again.",
            id
        )
    }
}

#[cfg(test)]
mod tests;
