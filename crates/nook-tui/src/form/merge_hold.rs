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
use crate::form_view::says::Says;
use crate::keys::fill;

use ratatui::style::Style;

pub(crate) use nook_client::merge_hold::why_not;

/// What the dialog for a release is about.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForRelease {
    /// What held the task back when the dialog was opened, or when the last refusal came.
    holds: Vec<MergeHold>,
    /// What the last drawing showed of the reasons, until the person goes on from there.
    view: Option<View>,
    /// The end of them was on the screen once.
    was_read: bool,
}

#[derive(Debug, Clone, Copy)]
struct View {
    rows: usize,
    has_end: bool,
}

impl ForRelease {
    pub(super) fn new(holds: Vec<MergeHold>) -> Self {
        Self {
            holds,
            ..Self::default()
        }
    }

    /// It shows this many `rows` of the reasons from the one at `first` on, and there are `all`.
    pub(crate) fn show(&mut self, first: usize, rows: usize, all: usize) {
        self.view = Some(View {
            rows,
            has_end: first + rows >= all,
        });
    }

    /// Something else can cover the dialog, or the screen has no room for it.
    pub(crate) fn was_drawn(&mut self, is_on_screen: bool) {
        self.view.take_if(|_| !is_on_screen);
        self.was_read = self.is_read();
    }

    pub(crate) fn is_read(&self) -> bool {
        self.was_read || self.view.is_some_and(|view| view.has_end)
    }
}

/// Until the person has seen every reason, this goes on to the next ones instead of a release.
/// Nothing is skipped if the screen did not show the last ones yet.
pub(super) fn reads_on(form: &mut Form) -> bool {
    let is_release = matches!(form.purpose, Purpose::Act(Action::LetNookMerge, _));
    if !is_release || form.release.was_read {
        return false;
    }
    form.scroll += form.release.view.take().map_or(0, |view| view.rows);
    let then = say!("Read on: after the last reason, enter lets nook merge it.");
    form.error = Some(then.to_owned());
    true
}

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
        return Request::release_merge(project, Seen { task, run }, &form.release.holds);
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

pub(crate) fn says_of_hold(overview: &Task, keys: &Keys) -> Vec<String> {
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

pub(crate) fn says_of_release(form: &Form, says: &mut Says, style: Style) {
    says.line(merge_hold::before_release(), style);
    for reason in merge_hold::reasons(&form.release.holds) {
        says.reason(&reason, style);
    }
    says.after("", style);
    says.after(merge_hold::after_release(), style);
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
