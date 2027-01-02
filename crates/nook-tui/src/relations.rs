//! How tasks belong together, and the way from the details of one task to those of another and
//! back.

use nook_protocol::dependency::BlockerStatus;
use nook_protocol::event::IssueChange;
use nook_protocol::issue::known::KnownIssueState;
use nook_protocol::queue::Priority;
use nook_protocol::subscription::LiveTasks;
use nook_protocol::task::{Task, TaskId, TaskState};
use nook_words::{said_by_daemon, say};

use crate::app::App;
use crate::details::{Details, Item, LeadsTo};
use crate::reader::Reading;
use crate::text::width;

/// The columns that the reason of a task keeps when something is said after it: `task 12 failed`
/// fits.
const REASON_KEEPS: usize = 14;

/// Where a task is, seen from the selected one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Before,
    After,
}

impl Side {
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Before => say!("Before", as "beside the chosen task"),
            Self::After => say!("After", as "beside the chosen task"),
        }
    }
}

/// What is shown about other tasks.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Relations {
    pub(crate) side: Option<Side>,
    waiting: usize,
}

impl Relations {
    pub(crate) fn of(task: &Task, selected: Option<&Task>, live: &LiveTasks) -> Self {
        let side = selected.and_then(|selected| {
            if selected.needs().contains(&task.id) {
                Some(Side::Before)
            } else if task.needs().contains(&selected.id) {
                Some(Side::After)
            } else {
                None
            }
        });
        let is_held = |other: &&Task| other.held_back_by.iter().any(|it| it.task == task.id);
        Self {
            side,
            waiting: live.tasks().filter(is_held).count(),
        }
    }

    /// In full, and in fewer words.
    pub(crate) fn notes(self, task: &Task) -> Option<[String; 2]> {
        let priority = task.effective_priority();
        let has_word = task.state.is_pending() && priority != Priority::Normal;
        let priority = has_word.then(|| {
            let taken_over = task.turn.as_ref().and_then(|turn| turn.taken_over);
            let word = priority.to_string();
            let for_task = |from| say!("{priority} for task {id}", priority = word, id = from);
            [
                taken_over.map_or_else(|| word.clone(), |over| for_task(over.from)),
                word.clone(),
            ]
        });
        let count = self.waiting;
        let waiting = (count > 0).then(|| {
            [
                say!(one "{count} waits for this", many "{count} wait for this", count = count),
                say!(one "{count} waits", many "{count} wait", count = count),
            ]
        });
        let all = [changed_issue(task), priority, waiting]
            .into_iter()
            .flatten();
        all.reduce(|[full, short], [more, less]| {
            [format!("{full} · {more}"), format!("{short} · {less}")]
        })
    }
}

fn changed_issue(task: &Task) -> Option<[String; 2]> {
    if task.state.is_closed() {
        return None;
    }
    let IssueChange {
        state,
        lost_label,
        has_new_text,
        new_blockers,
        lost_blockers,
        ..
    } = &task.issue_change;
    let state = match state {
        KnownIssueState::Open => None,
        KnownIssueState::Closed => Some(say!("closed", as "an issue")),
        KnownIssueState::NotPlanned => Some(say!("not planned", as "an issue")),
        KnownIssueState::Gone => Some(say!("gone", as "an issue")),
    };
    let blockers = !new_blockers.is_empty() || !lost_blockers.is_empty();
    let changes = [
        state,
        has_new_text.then_some(say!("new text")),
        blockers.then_some(say!("other blockers")),
        lost_label.then_some(say!("no label")),
    ];
    let changes: Vec<&str> = changes.into_iter().flatten().collect();
    let first = *changes.first()?;
    Some([
        format!("{} {}", say!("issue:"), nook_words::list(changes)),
        format!("{} {first}", say!("issue:")),
    ])
}

/// The notes get shorter first, and go before the reason says too little.
pub(crate) fn with_notes(
    notes: Option<[String; 2]>,
    room: usize,
    fit: impl Fn(usize) -> String,
) -> String {
    let Some([full, short]) = notes else {
        return fit(room);
    };
    let whole = format!("{} · {full}", fit(usize::MAX));
    if width(&whole) <= room {
        return whole;
    }
    let before = room.saturating_sub(width(&short) + 3);
    if before < REASON_KEEPS {
        return fit(room);
    }
    format!("{} · {short}", fit(before))
}

/// First what does not go on by itself, such as `task 3 failed · after task 12, #5`.
pub(crate) fn why_it_waits(task: &Task) -> String {
    let holders = &task.held_back_by;
    let behind = { task.stuck_behind().iter() }.filter(|holder| !holders.contains(holder));
    let mut parts = Vec::new();
    let mut after = Vec::new();
    for holder in holders.iter().chain(behind) {
        let id = holder.task;
        parts.push(match holder.state {
            TaskState::NeedsReview => say!("task {id} needs review", id),
            TaskState::Failed => say!("task {id} failed", id),
            TaskState::Error => say!("task {id} had an error", id),
            TaskState::Dropped => say!("task {id} was dropped", id),
            TaskState::Cleaned => say!("task {id} was cleaned", id),
            _ => {
                after.push(say!("task {id}", id));
                continue;
            }
        });
    }
    for blocker in &task.blocked_by {
        let issue = &blocker.issue;
        match blocker.status {
            BlockerStatus::Open => after.push(issue.to_string()),
            BlockerStatus::NotPlanned => parts.push(say!("{issue} is not planned", issue)),
            BlockerStatus::Unreadable { .. } => parts.push(say!("{issue} cannot be read", issue)),
            BlockerStatus::Task { .. } | BlockerStatus::Completed { .. } => {}
        }
    }
    if !after.is_empty() {
        parts.push(say!("after {tasks}", tasks = nook_words::list(after)));
    }
    if parts.is_empty() {
        return said_by_daemon(&task.reason).into_owned();
    }
    parts.join(" · ")
}

impl App {
    /// The part that has the keys keeps them. Returns whether there is such a reason.
    pub(crate) fn show_next_reason(&mut self) -> bool {
        let space = self.spaces.shown();
        let next = { self.details.as_ref() }
            .and_then(|details| details.next_reason(&space.looked(details.task)));
        let Some((at, _)) = next else {
            return false;
        };
        if let Some(details) = &mut self.details {
            details.choose(at);
        }
        true
    }

    /// Returns whether the chosen item opens something.
    pub(crate) fn follow_item(&mut self) -> bool {
        if self.details.as_mut().is_some_and(Details::show_more) {
            return true;
        }
        let item = self.details.as_ref().and_then(Details::current);
        match item.and_then(Item::leads_to) {
            Some(LeadsTo::Task(id)) => self.open_related(id),
            Some(LeadsTo::Page(url)) => self.open_if_on_github(say!("the page"), url),
            None => return false,
        }
        true
    }

    fn open_related(&mut self, task: TaskId) {
        let number = self.next_number();
        let Some(before) = self.details.take() else {
            return;
        };
        let next = Details::new(before.project.clone(), Reading::new(task, number));
        self.details = Some(next.after(Some(before)));
    }

    pub(crate) fn leave_details(&mut self) {
        let number = self.next_number();
        let open = self.details.take();
        self.details = open.and_then(|open| open.go_back(number));
        // That task can be gone by now.
        self.sync();
    }
}

#[cfg(test)]
mod tests;
