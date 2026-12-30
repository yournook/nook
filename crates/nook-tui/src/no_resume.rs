//! The dialog that keeps Nook from resuming a task by itself once the limit is over at which its
//! agent stopped.

use nook_client::clock::Now;
use nook_client::text::at;
use nook_core::ui_settings::Keys;
use nook_protocol::task::{Task, TaskId};

use crate::keys::fill;

/// What it does, in the list of the keys.
pub(crate) const ABOUT: &str = "keep it from resuming";

pub(crate) fn title(task: TaskId) -> String {
    format!("Keep task {task} from resuming?")
}

/// What Nook would do, and what happens instead. Each line fits into the dialog.
pub(crate) fn says(overview: &Task, now: Now<'_>, keys: &Keys) -> Vec<String> {
    if !overview.can_decline_resume() {
        // It went on while the dialog was open.
        return vec!["Nook does not plan to resume it anymore.".to_owned()];
    }
    let plan = match overview.next_start() {
        Some(next) if next.at > now.at => {
            format!("Nook would resume it by itself{}.", at(next.at, now))
        }
        Some(_) => "The limit is over, so it resumes as soon as it can.".to_owned(),
        None if { overview.by_hand.as_ref() }.is_some_and(|found| found.after_run) => {
            "The new commits in its branch put that off for now.".to_owned()
        }
        None => "Nook could not resume it yet, and keeps trying.".to_owned(),
    };
    let then = "It waits for you then. <resume> resumes it at any time.";
    vec![plan, fill(keys, then)]
}

/// What is said once it is done.
pub(crate) fn said(task: TaskId, keys: &Keys) -> String {
    let resumes = fill(keys, "<resume> resumes it.");
    format!("Nook does not resume task {task} by itself. {resumes}")
}

/// Why there is nothing to keep the task from.
pub(crate) fn why_not(task: TaskId) -> String {
    format!("Nook does not plan to resume task {task} by itself.")
}
