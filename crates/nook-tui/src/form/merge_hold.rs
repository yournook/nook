//! Nook merges a task by itself if the settings ask for it. Here a person holds it back from that,
//! or lets it go on.

use nook_client::merge_hold;
use nook_client::ui_settings::Keys;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::Request;
use nook_protocol::pull_request::{HoldChange, MergeHold};
use nook_protocol::status::TaskReport;
use nook_protocol::task::{Seen, Task, TaskId};
use nook_words::say;

use super::{Form, Purpose};
use crate::action::Action;
use crate::keys::fill;

pub(crate) use nook_client::merge_hold::why_not;

fn change_of(action: Action) -> HoldChange {
    if action == Action::LetNookMerge {
        HoldChange::Release
    } else {
        HoldChange::Hold
    }
}

pub(super) fn request(form: &Form, project: ProjectName, task: TaskId) -> Request {
    let run = form.run;
    if form.purpose == Purpose::Act(Action::LetNookMerge, task) {
        return Request::release_merge(project, Seen { task, run }, &form.releases);
    }
    Request::HoldMerge {
        project,
        task,
        run,
        held: true,
        shown: Vec::new(),
    }
}

pub(crate) fn about(action: Action) -> &'static str {
    if action == Action::LetNookMerge {
        say!("Let nook merge it by itself")
    } else {
        say!("Keep nook from merging it by itself")
    }
}

pub(crate) fn title(action: Action, task: TaskId) -> String {
    merge_hold::title(change_of(action), task)
}

/// Opened for one of the two, and a task that the daemon has changed meanwhile is that one still.
pub(crate) fn says(form: &Form, overview: &Task, keys: &Keys) -> Vec<String> {
    if form.purpose == Purpose::Act(Action::LetNookMerge, overview.id) {
        says_of_release(&form.releases)
    } else {
        says_of_hold(overview, keys)
    }
}

fn says_of_hold(overview: &Task, keys: &Keys) -> Vec<String> {
    let too_late = merge_hold::too_late(overview);
    let then = if too_late.is_some() {
        say!("If GitHub does not merge it, it waits for you. <hold_merge> lets nook do it again.")
    } else {
        say!("It waits for you then. <merge> merges it, and <hold_merge> lets nook do it again.")
    };
    { too_late.map(str::to_owned).into_iter() }
        .chain([fill(keys, then)])
        .collect()
}

fn says_of_release(holds: &[MergeHold]) -> Vec<String> {
    let mut says = merge_hold::says_of_release(holds);
    says.extend([String::new(), merge_hold::after_release().to_owned()]);
    says
}

/// Without `keys`, another task is the chosen one.
pub(crate) fn said(action: Action, task: &TaskReport, keys: Option<&Keys>) -> String {
    let said = merge_hold::said(change_of(action), task);
    match keys.filter(|_| said.waits_for_you) {
        Some(keys) => {
            let then = say!("<merge> merges it, <hold_merge> lets nook do it.");
            format!("{} {}", said.text, fill(keys, then))
        }
        None => said.text,
    }
}

#[cfg(test)]
mod tests;
