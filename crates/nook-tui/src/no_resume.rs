use nook_client::clock::Now;
use nook_client::text::at;
use nook_protocol::task::{Task, TaskId};
use nook_words::say;

use crate::keys::fill;
use nook_client::ui_settings::Keys;

pub(crate) fn about() -> &'static str {
    say!("Keep it from resuming")
}

pub(crate) fn title(task: TaskId) -> String {
    say!("Keep task {task} from resuming?", task)
}

/// Each line fits into the dialog.
pub(crate) fn says(overview: &Task, now: Now<'_>, keys: &Keys) -> Vec<String> {
    if !overview.can_decline_resume() {
        // It went on while the dialog was open.
        return vec![say!("nook does not plan to resume it anymore.").to_owned()];
    }
    let plan = match overview.next_start() {
        Some(next) if next.at > now.at => {
            say!("nook would resume it by itself{at}.", at = at(next.at, now))
        }
        Some(_) => say!("The limit is over, so it resumes as soon as it can.").to_owned(),
        None if { overview.by_hand.as_ref() }.is_some_and(|found| found.after_run) => {
            say!("The new commits in its branch put that off for now.").to_owned()
        }
        None => say!("nook could not resume it yet, and keeps trying.").to_owned(),
    };
    let then = say!("It waits for you then. <resume> resumes it at any time.");
    vec![plan, fill(keys, then)]
}

/// Without `keys`, another task is the chosen one.
pub(crate) fn said(task: TaskId, keys: Option<&Keys>) -> String {
    let resumes = keys.map_or_else(
        || say!("Choose it to resume it.").to_owned(),
        |keys| fill(keys, say!("<resume> resumes it.")),
    );
    say!(
        "nook does not resume task {task} by itself. {resumes}",
        task,
        resumes
    )
}

pub(crate) fn why_not(task: TaskId) -> String {
    say!("nook does not plan to resume task {task} by itself.", task)
}
