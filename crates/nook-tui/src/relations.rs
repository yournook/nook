//! How tasks belong together: what a card says about those that it waits for and those that
//! wait for it, and the way from the details of one task to those of another and back.

use nook_client::clock::Now;
use nook_protocol::dependency::BlockerStatus;
use nook_protocol::event::IssueChange;
use nook_protocol::issue::known::KnownIssueState;
use nook_protocol::queue::Priority;
use nook_protocol::subscription::LiveTasks;
use nook_protocol::task::{Task, TaskId, TaskState};

use crate::app::App;
use crate::card::{age, fit_reason};
use crate::details::{Details, Item, LeadsTo};
use crate::reader::Reading;
use crate::text::{fit, width};
use crate::theme::{Hue, Theme};

use ratatui::style::Style;

/// How many columns the reason of a task keeps when something is said after it: `high risk…`.
const REASON_KEEPS: usize = 10;

/// The fewest columns of a reason that are worth to be shown after something else: `waits…`.
const WORTH_READING: usize = 6;

/// Where a task is, seen from the selected one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    /// The selected one needs it.
    Before,
    /// It needs the selected one.
    After,
}

impl Side {
    /// The word that marks the task, so that color is not the only difference.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Before => "before",
            Self::After => "after",
        }
    }
}

/// What a card or a row of the list shows about other tasks.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Relations {
    pub(crate) side: Option<Side>,
    /// How many tasks it holds back.
    waiting: usize,
}

impl Relations {
    /// Those of `task` while `selected` is the selected one.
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

    /// What is different on GitHub since `task` started, its priority if it is to start and
    /// that is not the usual one, and how many tasks wait for it: in full, and in fewer
    /// words.
    pub(crate) fn notes(self, task: &Task) -> Option<[String; 2]> {
        let priority = task.effective_priority();
        let has_word = task.state.is_pending() && priority != Priority::Normal;
        let priority = has_word.then(|| {
            let taken_over = task.turn.as_ref().and_then(|turn| turn.taken_over);
            let from = taken_over.map(|over| format!(" for task {}", over.from));
            let word = priority.to_string();
            [word.clone() + &from.unwrap_or_default(), word]
        });
        let waiting = match self.waiting {
            0 => None,
            1 => Some("1 waits".to_owned()),
            count => Some(format!("{count} wait")),
        };
        let waiting = waiting.map(|short| [format!("{short} for this"), short]);
        let all = [changed_issue(task), priority, waiting]
            .into_iter()
            .flatten();
        all.reduce(|[full, short], [more, less]| {
            [format!("{full} · {more}"), format!("{short} · {less}")]
        })
    }

    /// What `task` says about itself, with its [notes](Self::notes), in at most `room` columns. The
    /// notes get shorter first. They are after the reason, and go before that says too little. A
    /// task that only waits for its turn says less with its reason, so there they are first.
    pub(crate) fn with_notes(self, task: &Task, now: Now<'_>, room: usize) -> String {
        let reason = |room| fit_reason(task, now, room);
        let Some([full, short]) = self.notes(task) else {
            return reason(room);
        };
        let are_first = task.state == TaskState::Queued;
        let both = |note: &str, reason: String| {
            if are_first {
                format!("{note} · {reason}")
            } else {
                format!("{reason} · {note}")
            }
        };
        let whole = both(&full, reason(usize::MAX));
        if width(&whole) <= room {
            return whole;
        }
        let left = room.saturating_sub(width(&short) + 3);
        match are_first {
            true if left < WORTH_READING => fit(&short, room),
            false if left < REASON_KEEPS => reason(room),
            _ => both(&short, reason(left)),
        }
    }

    /// What is at the right of a task: how it stands to the selected one, or else its age.
    pub(crate) fn side_or_age(self, task: &Task, now: Now<'_>, theme: Theme) -> (String, Style) {
        match self.side {
            Some(side) => (side.word().to_owned(), theme.bold(Hue::Blue)),
            None => (age(task.state_since, now.at), theme.fg(Hue::Dim)),
        }
    }
}

/// How the issue of `task` is not anymore as it was when the task started, in full and in
/// fewer words. The details have it in sentences.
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
        KnownIssueState::Closed => Some("closed"),
        KnownIssueState::NotPlanned => Some("not planned"),
        KnownIssueState::Gone => Some("gone"),
    };
    let blockers = !new_blockers.is_empty() || !lost_blockers.is_empty();
    let changes = [
        state,
        has_new_text.then_some("new text"),
        blockers.then_some("other blockers"),
        lost_label.then_some("no label"),
    ];
    let changes: Vec<&str> = changes.into_iter().flatten().collect();
    let first = changes.first()?;
    Some([
        format!("issue: {}", changes.join(", ")),
        format!("issue: {first}"),
    ])
}

/// Why a task in Waiting has not started, in the few words that a card has room for: first
/// what does not go on by itself, such as `task 3 failed · after task 12, #5`.
pub(crate) fn why_it_waits(task: &Task) -> String {
    let holders = &task.held_back_by;
    let behind = { task.stuck_behind().iter() }.filter(|holder| !holders.contains(holder));
    let mut parts = Vec::new();
    let mut after = Vec::new();
    for holder in holders.iter().chain(behind) {
        let name = format!("task {}", holder.task);
        let stopped = match holder.state {
            TaskState::NeedsReview => "needs review",
            TaskState::Failed => "failed",
            TaskState::Error => "had an error",
            TaskState::Dropped => "was dropped",
            TaskState::Cleaned => "was cleaned",
            _ => {
                after.push(name);
                continue;
            }
        };
        parts.push(format!("{name} {stopped}"));
    }
    for blocker in &task.blocked_by {
        let issue = &blocker.issue;
        match blocker.status {
            BlockerStatus::Open => after.push(issue.to_string()),
            BlockerStatus::NotPlanned => parts.push(format!("{issue} is not planned")),
            BlockerStatus::Unreadable { .. } => parts.push(format!("{issue} cannot be read")),
            BlockerStatus::Task { .. } | BlockerStatus::Completed { .. } => {}
        }
    }
    if !after.is_empty() {
        parts.push(format!("after {}", after.join(", ")));
    }
    if parts.is_empty() {
        return task.reason.clone();
    }
    parts.join(" · ")
}

impl App {
    /// Chooses the next reason that the user has not seen. The part that has the keys keeps them.
    /// Returns whether there is one.
    pub(crate) fn show_next_reason(&mut self) -> bool {
        let looked = &self.spaces.shown().looked;
        let next = { self.details.as_ref() }.and_then(|details| details.next_reason(looked));
        let Some((at, _)) = next else {
            return false;
        };
        if let Some(details) = &mut self.details {
            details.choose(at);
        }
        true
    }

    /// Opens the task or the page that the chosen item of the details is about, or what is seldom
    /// needed. Returns whether it is about one of them.
    pub(crate) fn follow_item(&mut self) -> bool {
        if self.details.as_mut().is_some_and(Details::show_more) {
            return true;
        }
        let item = self.details.as_ref().and_then(Details::current);
        match item.and_then(Item::leads_to) {
            Some(LeadsTo::Task(id)) => self.open_related(id),
            Some(LeadsTo::Page(url)) => self.open_if_on_github("the page", url),
            None => return false,
        }
        true
    }

    /// Opens the details of `task` over the ones that are open.
    fn open_related(&mut self, task: TaskId) {
        let number = self.next_number();
        let before = self.details.take();
        let next = Details::new(Reading::new(task, number));
        self.details = Some(next.after(before));
    }

    /// Goes back to the details from which the open ones were opened, or closes them.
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
