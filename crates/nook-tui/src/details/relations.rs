//! The tasks and issues that a task depends on, the tasks that need it, and where its branch
//! started, as the details show them.

use nook_client::clock::Now;
use nook_core::dependency::{Blocker, BlockerStatus};
use nook_core::status::TaskDetails;
use nook_core::subscription::LiveTasks;
use nook_core::task::{Task, TaskId};
use nook_core::ui_settings::{KeyAction, Keys};

use super::{Details, Item, ItemId, Section, Show, Tone, section};
use crate::card::{Standing, reason, title};
use crate::keys::name;
use crate::motion::Mark;
use crate::number::Numbered;

/// What `enter` or a click on an item opens.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LeadsTo {
    Task(TaskId),
    Issue(Numbered),
    /// A page on GitHub.
    Page(String),
}

impl Item {
    /// What the item opens, if it is about another task, an issue without one, or a page.
    pub(crate) fn leads_to(&self) -> Option<LeadsTo> {
        match &self.id {
            ItemId::Related(task) => Some(LeadsTo::Task(*task)),
            ItemId::Blocker(_) => self.number.clone().map(LeadsTo::Issue),
            _ => self.page.clone().map(LeadsTo::Page),
        }
    }
}

impl Details {
    /// Shows the tasks that this one depends on and those that need it as they are now.
    /// Other tasks change without this one, so they are not in its results. They matter most
    /// before the task has started, and are at the end afterwards.
    pub(crate) fn relate(&mut self, live: &LiveTasks, now: Now<'_>, keys: &Keys) {
        let key = &name(keys, KeyAction::Open);
        let Some(task) = live.task(self.task) else {
            return;
        };
        // Until the results were read, the list says so.
        if self.reading.results.is_none() {
            return;
        }
        let is_other = |it: &Item| matches!(it.id, ItemId::Related(_) | ItemId::Blocker(_));
        let has_others = |section: &Section| section.items.iter().any(is_other);
        self.sections.retain(|section| !has_others(section));
        let tasks = { task.needs().into_iter() }.filter_map(|id| live.task(id));
        let blockers = { task.blocked_by.iter() }.filter_map(|it| blocker(task.id, it, key));
        let depends_on = tasks.map(|other| related(other, now, key)).chain(blockers);
        let needed_by = live
            .tasks()
            .filter(|other| other.needs().contains(&task.id));
        let lists: [(&str, Vec<Item>); 2] = [
            ("Depends on", depends_on.collect()),
            (
                "Needed by",
                needed_by.map(|other| related(other, now, key)).collect(),
            ),
        ];
        let lists = lists.into_iter().filter(|(_, items)| !items.is_empty());
        let lists = lists.map(|(title, items)| section(title, Tone::Busy, items));
        // What was asked is always first.
        let at = if task.state.is_pending() {
            1
        } else {
            self.sections.len()
        };
        self.sections.splice(at..at, lists);
    }

    /// The same details, opened from those `before`.
    pub(crate) fn after(mut self, before: Option<Self>) -> Self {
        self.before = before.map(Box::new);
        self
    }

    /// The details from which these were opened. Nobody followed their task meanwhile, so
    /// their results are read again under `number`.
    pub(crate) fn go_back(self, number: u64) -> Option<Self> {
        let mut before = *self.before?;
        before.reading.outdated(number);
        Some(before)
    }

    /// The task whose details are open again after [`Self::go_back`].
    pub(crate) fn came_from(&self) -> Option<TaskId> {
        self.before.as_ref().map(|before| before.task)
    }
}

/// Another task, with its number, its title, and its state. The color of its mark never says
/// that this task needs the user. `key` opens it.
fn related(other: &Task, now: Now<'_>, key: &str) -> Item {
    let state = other.state.as_str().replace('_', " ");
    let mark = match Standing::of(other).mark {
        // It says where the other task is, and nothing here goes on.
        Mark::Runs => Mark::Still("▸"),
        mark @ Mark::Still(_) => mark,
    };
    let tone = if other.state.is_done() {
        Tone::Good
    } else {
        Tone::Quiet
    };
    // How long it is quiet would not go on here.
    let why = if other.state.is_active() {
        state.clone()
    } else {
        format!("{state}: {}", reason(other, now))
    };
    let name = format!("task {}", other.id);
    let text = format!("{}\n\n{why}\n\n{key} opens {name}.", title(other));
    Item {
        mark: Some((mark, tone)),
        right: state,
        title: name.clone(),
        ..Item::new(
            ItemId::Related(other.id),
            format!("{name}  {}", title(other)),
            Show::Text(text),
        )
    }
}

/// An issue without a task that blocks the issue of `task`. One with a task is among the
/// tasks. `key` opens it.
fn blocker(task: TaskId, blocker: &Blocker, key: &str) -> Option<Item> {
    let (mark, tone, state) = match blocker.status {
        BlockerStatus::Task { .. } => return None,
        BlockerStatus::Open => ("·", Tone::Quiet, "open"),
        BlockerStatus::Completed { .. } => ("✓", Tone::Good, "closed"),
        BlockerStatus::NotPlanned => ("-", Tone::Quiet, "not planned"),
        BlockerStatus::Unreadable { .. } => ("!", Tone::Quiet, "not known"),
    };
    let issue = &blocker.issue;
    let text = format!("{blocker}\n\nNo task is from this issue. {key} shows what Nook knows.");
    Some(Item {
        mark: Some((Mark::Still(mark), tone)),
        right: state.to_owned(),
        number: Some(Numbered::Blocker(task, issue.clone())),
        ..Item::new(
            ItemId::Blocker(issue.clone()),
            format!("issue {issue}"),
            Show::Text(text),
        )
    })
}

/// The commit at which the branch of the task started, and the tasks whose changes that has.
pub(super) fn start(details: &TaskDetails) -> Option<Section> {
    let start = details.start.as_ref()?;
    let commit = &start.commit;
    let said = start.describe().unwrap_or_else(|| {
        let short = commit.get(..7).unwrap_or(commit);
        format!("{short} without changes of other tasks")
    });
    let title = "where it started";
    let text = format!("Its branch started at {said}.\n\n{commit}");
    let item = Item {
        title: title.to_owned(),
        ..Item::new(ItemId::Start, said, Show::Text(text))
    };
    Some(section(title, Tone::Busy, vec![item]))
}
