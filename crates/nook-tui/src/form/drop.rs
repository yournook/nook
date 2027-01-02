use nook_client::text::one_line;
use nook_protocol::task::{Task, TaskId};
use nook_protocol::worktree::{DropOutcome, Ended};
use nook_words::{said_by_daemon, say};

use super::said::shows_closed;
use crate::app::App;
use crate::form_view::says::Says;
use crate::keys::fill;
use crate::theme::{Hue, Theme};
use nook_client::ui_settings::Keys;

pub(crate) fn is_cancelled(app: &App, task: TaskId) -> bool {
    let overview = app.spaces.shown().live.task(task);
    overview.is_some_and(Task::never_ran)
}

pub(crate) fn says(task: TaskId, overview: Option<&Task>, theme: Theme, says: &mut Says) {
    let text = theme.fg(Hue::Text);
    if overview.is_some_and(Task::never_ran) {
        says.title = say!("Cancel task {task}?", task);
        says.line(
            say!("It has never run, so there is nothing to remove."),
            text,
        );
    } else {
        says.title = say!("Drop task {task}?", task);
        says.line(say!("The worktree is removed."), text);
        let branch = overview.map_or("", |overview| &overview.branch);
        let kept = say!("The branch {branch} and the logs are kept.", branch);
        says.line(&kept, text);
        says.line(
            say!("Uncommitted changes are committed to the branch."),
            text,
        );
        let deleted = say!("Ignored files, such as build output, are deleted.");
        says.line(deleted, theme.fg(Hue::Dim));
    }
    says.lines(&["", say!("Why, if you want to keep a note")], text);
}

/// Also says that the teardown did not succeed or that files are left.
pub(super) fn said(ended: &Ended<DropOutcome>, keys: &Keys) -> String {
    let id = ended.task.id;
    let where_it_is = fill(keys, shows_closed());
    let text = match &ended.outcome {
        DropOutcome::Cancelled => say!("Cancelled task {id}. {shows}", id, shows = where_it_is),
        DropOutcome::WorktreeRemoved {
            saved: Some(commit),
        } => {
            let commit = commit.get(..12).unwrap_or(commit);
            say!(
                "Dropped task {id}. Its uncommitted changes are in commit {commit}.",
                id,
                commit
            )
        }
        _ => say!("Dropped task {id}. {shows}", id, shows = where_it_is),
    };
    let problems = [&ended.teardown_failure, &ended.left].into_iter().flatten();
    problems.fold(text, |text, problem| {
        format!(
            "{text} {}",
            say!(
                "But {warning}.",
                warning = one_line(&said_by_daemon(problem))
            )
        )
    })
}
