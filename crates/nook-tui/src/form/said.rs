use nook_client::text::one_line;
use nook_protocol::hold;
use nook_protocol::protocol::Response;
use nook_protocol::pull_request::YOU_DECIDE;
use nook_protocol::queue::Turn;
use nook_protocol::status::TaskReport;
use nook_protocol::task::{TaskId, TaskState};

use super::Purpose;
use super::answers::unexpected;
use super::drop;
use crate::action::Action;
use crate::app::Bottom;
use crate::keys::fill;
use crate::ui_settings::Keys;
use crate::{no_resume, prompt_form};

/// Why the `task` waits: because of its closed pull request, for the same files as one that runs, or
/// `for_what`.
fn why_it_waits(task: &TaskReport, for_what: &str) -> String {
    let same_files = task.turn.as_deref().and_then(Turn::same_files_hold);
    if task.is_left_in_the_queue() {
        format!("because {YOU_DECIDE}")
    } else if let Some(hold) = same_files {
        format!("because {hold}")
    } else {
        format!("for {for_what}")
    }
}

pub(crate) fn what_it_waits_for(task: &TaskReport) -> &'static str {
    let turn = task.turn.as_deref();
    let conflict = turn.and_then(|turn| turn.open_conflict(&task.held_back_by));
    match task.state {
        TaskState::Waiting if conflict.is_some() => "you to solve a conflict",
        TaskState::Waiting => "other tasks",
        _ => hold::lacks(&task.reason).unwrap_or("a slot"),
    }
}

/// Empty unless a disk is short.
pub(super) fn but_short(reason: &str) -> String {
    let warning = hold::warning(reason).map(one_line);
    warning.map_or_else(String::new, |warning| format!(" But {warning}."))
}

/// For [`fill`].
pub(crate) const SHOWS_CLOSED: &str = "<closed> shows the closed tasks.";

fn said_of_stop(task: &TaskReport) -> Bottom {
    let id = task.id;
    match task.state {
        TaskState::Error => Bottom::done(format!("Stopped task {id}.")),
        // Something else needs a look, so only the conversation ended. Another stop ends the gates.
        TaskState::Verifying => Bottom::Message(format!(
            "Stopped the conversation about task {id}. Its gates come next."
        )),
        // It ended by itself, or it is as before a conversation in which nothing happened.
        state => Bottom::Message(format!("Task {id} has ended, and is {state}.")),
    }
}

fn said_of_push(id: TaskId, number: u64, keys: Option<&Keys>) -> String {
    let merges = keys.map_or_else(
        || "Merging stays with you.".to_owned(),
        |keys| fill(keys, "<merge> merges it once GitHub allows it."),
    );
    format!("Task {id} is in pull request #{number}. {merges}")
}

fn said_of_approval(id: TaskId, goes_on: bool, keys: Option<&Keys>) -> String {
    match keys {
        _ if !goes_on => {
            format!("Approved task {id}. Nothing is merged. Merging stays with you.")
        }
        Some(keys) => {
            let opens = fill(keys, "<pull_request> opens a pull request.");
            format!("Approved task {id}. {opens} Nothing is merged.")
        }
        None => format!("Task {id} is approved. Choose it to open a pull request."),
    }
}

fn said_of_rejection(id: TaskId, keys: Option<&Keys>) -> String {
    let next = keys.map_or_else(
        || "Choose it to resume or retry it.".to_owned(),
        |keys| fill(keys, "<resume> resumes it, <retry> retries it."),
    );
    format!("Rejected task {id}. {next}")
}

/// `goes_on` is whether an approved task can get a pull request, and `is_chosen` whether the keys
/// for a task act on this one now. If not, none of them is named.
pub(crate) fn said(
    purpose: Purpose,
    response: &Response,
    goes_on: bool,
    is_chosen: bool,
    keys: &Keys,
) -> Bottom {
    let for_it = is_chosen.then_some(keys);
    let (task, dropped) = match response {
        Response::Task(task) => (task, None),
        Response::TaskDecided { task, .. } => (task.as_ref(), None),
        Response::PullRequest { task, pull_request } => {
            return Bottom::Message(said_of_push(task.id, pull_request.number, for_it));
        }
        Response::TaskDropped(ended) => (ended.task.as_ref(), Some(drop::said(ended, keys))),
        Response::IssueOpened(opened) => {
            let number = opened.issue.number;
            return Bottom::done(match purpose.task() {
                Some(task) => format!("Opened issue #{number} from the note of task {task}."),
                None => format!("Opened issue #{number}."),
            });
        }
        other => return unexpected(other),
    };
    let id = task.id;
    let is_pushed = matches!(response, Response::TaskDecided { is_pushed, .. } if *is_pushed);
    let waits = task.state.is_pending();
    let for_what = what_it_waits_for(task);
    let why = why_it_waits(task, for_what);
    let text = match purpose {
        // It has an answer of its own.
        Purpose::Issue(_) => return unexpected(response),
        Purpose::New if waits => {
            format!("Created task {id} on {}. It waits {why}.", task.branch)
        }
        Purpose::New => {
            let but = but_short(&task.reason);
            format!("Created task {id} on {}.{but}", task.branch)
        }
        Purpose::Act(Action::Approve, _) if is_pushed => {
            format!("Approved task {id}. nook pushes it to a pull request. Nothing is merged.")
        }
        Purpose::Act(Action::Approve, _) => said_of_approval(id, goes_on, for_it),
        Purpose::Act(Action::Reject, _) => said_of_rejection(id, for_it),
        Purpose::Act(Action::Stop, _) => return said_of_stop(task),
        Purpose::Act(Action::Change, _) if waits => {
            format!("Changed task {id}. It waits {why}.")
        }
        Purpose::Act(Action::Change, _) => format!("Changed task {id}. It starts now."),
        Purpose::Act(Action::Fix, _) if waits => {
            format!("Task {id} waits for {for_what} and is then fixed.")
        }
        Purpose::Act(Action::Fix, _) => format!("The agent fixes task {id}."),
        Purpose::Act(Action::Resume, _) if waits => {
            format!("Task {id} waits for {for_what} and then goes on.")
        }
        Purpose::Act(Action::Resume, _) => format!("The agent of task {id} goes on."),
        Purpose::Act(Action::Retry, _) if waits => {
            format!("Task {id} waits for {for_what} and then runs again.")
        }
        Purpose::Act(Action::Retry, _) => format!("Task {id} runs again."),
        Purpose::Act(Action::Prompt, _) => prompt_form::said(task),
        Purpose::Act(Action::NoResume, _) => no_resume::said(id, for_it),
        Purpose::Act(Action::PullRequest, _) => format!("Pushed task {id}."),
        Purpose::Act(Action::Merge, _) if task.state == TaskState::Merged => {
            let shows = fill(keys, SHOWS_CLOSED);
            format!("Merged and closed task {id}. {shows}")
        }
        // GitHub did not say so yet, or the task has something that was not pushed.
        Purpose::Act(Action::Merge, _) => {
            format!("Merged the pull request of task {id}. The task is still open.")
        }
        Purpose::Act(Action::Close, _) if task.state == TaskState::Passed && is_chosen => {
            let next = fill(keys, "<fix> does it again, <drop> drops it.");
            format!("Closed the pull request of task {id}. {next}")
        }
        Purpose::Act(Action::Close, _) => format!("Closed the pull request of task {id}."),
        Purpose::Act(Action::Update | Action::Recheck, _) => {
            format!("The gates of task {id} run again.")
        }
        Purpose::Act(Action::Drop, _) => {
            let shows = || fill(keys, SHOWS_CLOSED);
            dropped.unwrap_or_else(|| format!("Dropped task {id}. {}", shows()))
        }
    };
    match purpose {
        // They say what comes next, or which commit has the changes.
        Purpose::Act(
            Action::Approve | Action::Reject | Action::Merge | Action::Close | Action::Drop,
            _,
        ) => Bottom::Message(text),
        _ => Bottom::done(text),
    }
}
