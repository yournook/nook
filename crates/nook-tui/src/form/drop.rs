//! The dialog that drops a task, or cancels one that has never run.

use nook_client::text::one_line;
use nook_protocol::task::{Task, TaskId};
use nook_protocol::worktree::{DropOutcome, Ended};

use super::said::SHOWS_CLOSED;
use crate::app::App;
use crate::form_view::says::Says;
use crate::keys::fill;
use crate::theme::{Hue, Theme};
use crate::ui_settings::Keys;

/// What is above the field for the note.
const WHY: &str = "Why, if you want to keep a note";

pub(crate) fn is_cancelled(app: &App, task: TaskId) -> bool {
    let overview = app.spaces.shown().live.task(task);
    overview.is_some_and(Task::never_ran)
}

pub(crate) fn says(task: TaskId, overview: Option<&Task>, theme: Theme, says: &mut Says) {
    let text = theme.fg(Hue::Text);
    if overview.is_some_and(Task::never_ran) {
        says.title = format!("Cancel task {task}?");
        says.line("It has never run, so there is nothing to remove.", text);
    } else {
        says.title = format!("Drop task {task}?");
        says.line("The worktree is removed.", text);
        let branch = overview.map_or("", |overview| &overview.branch);
        let kept = format!("The branch {branch} and the logs are kept.");
        says.line(&kept, text);
        says.line("Uncommitted changes are committed to the branch.", text);
        let deleted = "Ignored files, such as build output, are deleted.";
        says.line(deleted, theme.fg(Hue::Dim));
    }
    says.lines(&["", WHY], text);
}

/// What is said after a task was dropped, also if its teardown did not succeed or files are left.
pub(super) fn said(ended: &Ended<DropOutcome>, keys: &Keys) -> String {
    let id = ended.task.id;
    let where_it_is = fill(keys, SHOWS_CLOSED);
    let text = match &ended.outcome {
        DropOutcome::Cancelled => format!("Cancelled task {id}. {where_it_is}"),
        DropOutcome::WorktreeRemoved {
            saved: Some(commit),
        } => {
            let commit = commit.get(..12).unwrap_or(commit);
            format!("Dropped task {id}. Its uncommitted changes are in commit {commit}.")
        }
        _ => format!("Dropped task {id}. {where_it_is}"),
    };
    let problems = [&ended.teardown_failure, &ended.left].into_iter().flatten();
    problems.fold(text, |text, problem| {
        format!("{text} But {}.", one_line(problem))
    })
}
