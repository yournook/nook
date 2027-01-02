use nook_client::text::one_line;
use nook_protocol::hold;
use nook_protocol::protocol::Response;
use nook_protocol::pull_request::you_decide;
use nook_protocol::queue::Turn;
use nook_protocol::status::TaskReport;
use nook_protocol::task::{TaskId, TaskState};
use nook_words::{said_by_daemon, say};

use super::Purpose;
use super::answers::unexpected;
use super::{drop, merge_hold};
use crate::action::Action;
use crate::app::Bottom;
use crate::keys::fill;
use crate::{no_resume, prompt_form};
use nook_client::ui_settings::Keys;

/// Why the `task` waits: because of its closed pull request, for the same files as one that runs, or
/// `for_what`.
fn why_it_waits(task: &TaskReport, for_what: &str) -> String {
    let same_files = task.turn.as_deref().and_then(Turn::same_files_hold);
    if task.is_left_in_the_queue() {
        say!("because {why}", why = you_decide())
    } else if let Some(hold) = same_files {
        say!("because {why}", why = hold)
    } else {
        say!("for {what}", what = for_what)
    }
}

pub(crate) fn what_it_waits_for(task: &TaskReport) -> &'static str {
    let turn = task.turn.as_deref();
    let conflict = turn.and_then(|turn| turn.open_conflict(&task.held_back_by));
    match task.state {
        TaskState::Waiting if conflict.is_some() => say!("you to solve a conflict"),
        TaskState::Waiting => say!("other tasks"),
        _ => hold::lacks(&task.reason).map_or(say!("a slot"), |lacks| {
            nook_words::translation(lacks).unwrap_or(lacks)
        }),
    }
}

/// Empty unless a disk is short.
pub(super) fn but_short(reason: &str) -> String {
    let warning = hold::warning(reason).map(|it| one_line(&said_by_daemon(it)));
    warning.map_or_else(String::new, |warning| {
        format!(" {}", say!("But {warning}.", warning))
    })
}

/// For [`fill`].
pub(crate) fn shows_closed() -> &'static str {
    say!("<closed> shows the closed tasks.")
}

fn said_of_stop(task: &TaskReport) -> Bottom {
    let id = task.id;
    match task.state {
        TaskState::Error => Bottom::done(say!("Stopped task {id}.", id)),
        // Something else needs a look, so only the conversation ended. Another stop ends the gates.
        TaskState::Verifying => Bottom::Message(say!(
            "Stopped the conversation about task {id}. Its gates come next.",
            id
        )),
        // It ended by itself, or it is as before a conversation in which nothing happened.
        state => Bottom::Message(say!(
            "Task {id} has ended, and is {state}.",
            id,
            state = state.words()
        )),
    }
}

fn said_of_push(id: TaskId, number: u64, keys: Option<&Keys>) -> String {
    let merges = keys.map_or_else(
        || say!("Merging stays with you.").to_owned(),
        |keys| fill(keys, say!("<merge> merges it once GitHub allows it.")),
    );
    say!(
        "Task {id} is in pull request #{number}. {merges}",
        id,
        number,
        merges
    )
}

fn said_of_approval(id: TaskId, goes_on: bool, keys: Option<&Keys>) -> String {
    match keys {
        _ if !goes_on => {
            say!(
                "Approved task {id}. Nothing is merged. Merging stays with you.",
                id
            )
        }
        Some(keys) => {
            let opens = fill(keys, say!("<pull_request> opens a pull request."));
            say!("Approved task {id}. {opens} Nothing is merged.", id, opens)
        }
        None => say!(
            "Task {id} is approved. Choose it to open a pull request.",
            id
        ),
    }
}

fn said_of_rejection(id: TaskId, keys: Option<&Keys>) -> String {
    let next = keys.map_or_else(
        || say!("Choose it to resume or retry it.").to_owned(),
        |keys| fill(keys, say!("<resume> resumes it, <retry> retries it.")),
    );
    say!("Rejected task {id}. {next}", id, next)
}

/// `why_it_waits` is `None` if it does not.
fn said_of_new(task: &TaskReport, why_it_waits: Option<&str>) -> String {
    let (id, branch) = (task.id, &task.branch);
    match why_it_waits {
        Some(why) => say!(
            "Created task {id} on {branch}. It waits {why}.",
            id,
            branch,
            why
        ),
        None => say!("Created task {id} on {branch}.", id, branch) + &but_short(&task.reason),
    }
}

/// `goes_on` is whether an approved task can get a pull request, and `is_chosen` whether the keys
/// for a task act on this one now. If not, none of them is named.
fn said_of_merge(task: &TaskReport, keys: &Keys) -> String {
    let id = task.id;
    if task.state == TaskState::Merged {
        let shows = fill(keys, shows_closed());
        return say!("Merged and closed task {id}. {shows}", id, shows);
    }
    // GitHub did not say so yet, or the task has something that was not pushed.
    say!(
        "Merged the pull request of task {id}. The task is still open.",
        id
    )
}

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
                Some(task) => say!(
                    "Opened issue #{number} from the note of task {task}.",
                    number,
                    task
                ),
                None => say!("Opened issue #{number}.", number),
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
        Purpose::NoteLine(_) => say!("Changed your notes on the lines of task {id}.", id),
        Purpose::New => said_of_new(task, waits.then_some(&*why)),
        Purpose::Act(Action::Approve, _) if is_pushed => {
            say!(
                "Approved task {id}. nook pushes it to a pull request. Nothing is merged.",
                id
            )
        }
        Purpose::Act(Action::Approve, _) => said_of_approval(id, goes_on, for_it),
        Purpose::Act(Action::Reject, _) => said_of_rejection(id, for_it),
        Purpose::Act(Action::Stop, _) => return said_of_stop(task),
        Purpose::Act(Action::Change, _) if waits => {
            say!("Changed task {id}. It waits {why}.", id, why)
        }
        Purpose::Act(Action::Change, _) => say!("Changed task {id}. It starts now.", id),
        Purpose::Act(Action::Fix, _) if waits => {
            say!(
                "Task {id} waits for {for_what} and is then fixed.",
                id,
                for_what
            )
        }
        Purpose::Act(Action::Fix, _) => say!("The agent fixes task {id}.", id),
        Purpose::Act(Action::Resume, _) if waits => {
            say!(
                "Task {id} waits for {for_what} and then goes on.",
                id,
                for_what
            )
        }
        Purpose::Act(Action::Resume, _) => say!("The agent of task {id} goes on.", id),
        Purpose::Act(Action::Retry, _) if waits => {
            say!(
                "Task {id} waits for {for_what} and then runs again.",
                id,
                for_what
            )
        }
        Purpose::Act(Action::Retry, _) => say!("Task {id} runs again.", id),
        Purpose::Act(Action::Prompt, _) => prompt_form::said(task),
        Purpose::Act(Action::NoResume, _) => no_resume::said(id, for_it),
        Purpose::Act(action @ (Action::HoldMerge | Action::LetNookMerge), _) => {
            merge_hold::said(action, task, for_it)
        }
        Purpose::Act(Action::PullRequest, _) => say!("Pushed task {id}.", id),
        Purpose::Act(Action::Merge, _) => said_of_merge(task, keys),
        Purpose::Act(Action::Close, _) if task.state == TaskState::Passed && is_chosen => {
            let next = fill(keys, say!("<fix> does it again, <drop> drops it."));
            say!("Closed the pull request of task {id}. {next}", id, next)
        }
        Purpose::Act(Action::Close, _) => say!("Closed the pull request of task {id}.", id),
        Purpose::Act(Action::Update | Action::Recheck, _) => {
            say!("The gates of task {id} run again.", id)
        }
        Purpose::Act(Action::Drop, _) => {
            let shows = || fill(keys, shows_closed());
            dropped.unwrap_or_else(|| say!("Dropped task {id}. {shows}", id, shows = shows()))
        }
    };
    match purpose {
        // They say what comes next, or which commit has the changes.
        Purpose::Act(
            Action::Approve
            | Action::Reject
            | Action::Merge
            | Action::HoldMerge
            | Action::LetNookMerge
            | Action::Close
            | Action::Drop,
            _,
        ) => Bottom::Message(text),
        _ => Bottom::done(text),
    }
}
