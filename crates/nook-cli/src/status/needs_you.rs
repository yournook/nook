//! Why a task needs the user and what they can do, as the daemon [decided](nook_core::cause) it.

use std::path::Path;

use nook_client::Address;
use nook_client::clock::Now;
use nook_client::text::{at, one_line};
use nook_core::cause::{Action, ActionKind, Cause, CauseKind, Place};
use nook_core::status::TaskReport;

use super::{output_files, section, step_name};
use crate::host;

/// The most places that are named for one cause. The details name the others too.
const PLACES: usize = 3;

/// The causes with where each can be seen, and then the commands, with what helps best first.
pub(super) fn sections(daemon: &Address, task: &TaskReport, now: Now<'_>) -> String {
    let Some(needs_you) = &task.needs_you else {
        return String::new();
    };
    let causes = needs_you.causes.iter();
    let rows: Vec<_> = causes
        .flat_map(|cause| rows_of(daemon, task, cause, now))
        .map(|line| [line])
        .collect();
    let mut text = section("why it needs you", &rows);
    if !needs_you.actions.is_empty() {
        let actions = needs_you.actions.iter();
        let actions: Vec<_> = actions.map(|action| row_of(daemon, action)).collect();
        text += &section("what you can do, with what helps best first", &actions);
    }
    text
}

fn rows_of(daemon: &Address, task: &TaskReport, cause: &Cause, now: Now<'_>) -> Vec<String> {
    // The facts above have the reason.
    let is_reason = cause.detail.as_ref() == Some(&task.reason);
    let text = if is_reason {
        cause.text.clone()
    } else {
        cause.describe()
    };
    let over = match cause.over_at {
        None => String::new(),
        Some(over) if over <= now.at => ", which is over now".to_owned(),
        Some(over) => match at(over, now) {
            // No calendar has the time.
            at if at.is_empty() => at,
            at => format!(", which is over{at}"),
        },
    };
    let places = cause.look_at.iter().take(PLACES);
    let places = places.map(|place| format!("  see {}", place_of(daemon, task, place)));
    let more = cause.look_at.len().saturating_sub(PLACES);
    let more = (more > 0).then(|| format!("  and {more} more"));
    [one_line(&host::commands_in(daemon, &text)) + &over]
        .into_iter()
        .chain(places)
        .chain(more)
        .collect()
}

/// Where to look, as something to open or to type.
fn place_of(daemon: &Address, task: &TaskReport, place: &Place) -> String {
    let path = |path: &Path| one_line(&path.to_string_lossy());
    let command = |words: &str| format!("`{}`", host::command_for(daemon, words));
    match place {
        Place::Log { name, run, files } => {
            let files = match files.as_slice() {
                [stdout, _] => output_files(stdout),
                files => files
                    .iter()
                    .map(|it| path(it))
                    .collect::<Vec<_>>()
                    .join(", "),
            };
            format!("{}: {files}", step_name(name, run.unwrap_or(1)))
        }
        Place::File { path, line } => {
            let line = line.map_or_else(String::new, |line| format!(":{line}"));
            one_line(path) + &line
        }
        Place::Message { run } => command(&format!("task message {} --run {run}", task.id)),
        Place::Diff => command(&format!("task diff {}", task.id)),
        Place::Page { url } => one_line(url),
        Place::Worktree { path: worktree } => path(worktree),
    }
}

fn row_of(daemon: &Address, action: &Action) -> [String; 2] {
    let command = action.command.as_deref();
    let command = command.map(|command| {
        let words = command.strip_prefix("nook ").unwrap_or(command);
        host::command_for(daemon, words)
    });
    let command = command.unwrap_or_else(|| {
        let is_later = action.kind == ActionKind::Wait;
        if is_later { "later" } else { "by hand" }.to_owned()
    });
    // It names a command that has to wait, or one that is in an error.
    let does = host::commands_in(daemon, &action.does);
    [command, one_line(&does)]
}

/// The first cause that the rest of the line about `task` in the list does not say, and how many
/// more there are.
pub(super) fn in_the_list(daemon: &Address, task: &TaskReport) -> Option<String> {
    let mut causes = { task.needs_you.iter() }
        .flat_map(|needs_you| &needs_you.causes)
        .filter(|cause| !is_in_the_line(cause.kind));
    let first = one_line(&host::commands_in(daemon, &causes.next()?.describe()));
    Some(match causes.count() {
        0 => first,
        1 => format!("{first} · 1 more reason"),
        more => format!("{first} · {more} more reasons"),
    })
}

/// Whether the reason of the task, or what else its line in the list has, says it already.
fn is_in_the_line(kind: CauseKind) -> bool {
    match kind {
        CauseKind::StuckBehind
        | CauseKind::StartConflict
        | CauseKind::NotPlanned
        | CauseKind::Answer
        | CauseKind::Review
        | CauseKind::NoteLeft
        | CauseKind::NothingChanged
        | CauseKind::ResultChanged
        | CauseKind::Rejected
        | CauseKind::ConversationGone
        | CauseKind::GateFailed
        | CauseKind::GateTimedOut
        | CauseKind::LimitReached
        | CauseKind::PreparationFailed
        | CauseKind::AgentFailed
        | CauseKind::AgentTimedOut
        | CauseKind::StoppedByPerson
        | CauseKind::DaemonStopped
        | CauseKind::GitSettingsChanged
        | CauseKind::CommitFailed
        | CauseKind::GateNotRun
        | CauseKind::Unknown
        | CauseKind::StartFailed
        | CauseKind::EarlierChanged
        | CauseKind::UpdateConflict => true,
        CauseKind::UpdateFailed
        | CauseKind::PullRequestClosed
        | CauseKind::PullRequestMerged
        | CauseKind::NotClosed
        | CauseKind::PullRequestConflict
        | CauseKind::ChangesRequested
        | CauseKind::CiFailed
        | CauseKind::CiCutOff
        | CauseKind::PushFailed => false,
    }
}

#[cfg(test)]
mod tests;
