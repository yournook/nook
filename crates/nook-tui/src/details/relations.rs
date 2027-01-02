//! The tasks and issues that a task depends on, the tasks that need it, and where its branch
//! started.

use nook_client::clock::Now;
use nook_protocol::dependency::{Blocker, BlockerStatus};
use nook_protocol::status::TaskDetails;
use nook_protocol::subscription::LiveTasks;
use nook_protocol::task::{Task, TaskId};
use nook_words::say;

use super::{Details, Item, ItemId, Section, Show, Tone, section};
use crate::card::{reason, standing};
use crate::keys::name;
use crate::motion::Mark;
use crate::text::sentence;
use nook_client::ui_settings::{KeyAction, Keys};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LeadsTo {
    Task(TaskId),
    Page(String),
}

impl Item {
    pub(crate) fn leads_to(&self) -> Option<LeadsTo> {
        match &self.id {
            ItemId::Related(task) => Some(LeadsTo::Task(*task)),
            _ => self.page.clone().map(LeadsTo::Page),
        }
    }
}

impl Details {
    /// Other tasks change without this one, so they are not in its results. They matter most before
    /// the task has started, and are seldom needed afterwards.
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
        let blockers = { task.blocked_by.iter() }.filter_map(blocker);
        let depends_on = tasks.map(|other| related(other, now, key)).chain(blockers);
        let needed_by = live
            .tasks()
            .filter(|other| other.needs().contains(&task.id));
        let lists: [(&str, Vec<Item>); 2] = [
            (say!("Depends on"), depends_on.collect()),
            (
                say!("Needed by"),
                needed_by.map(|other| related(other, now, key)).collect(),
            ),
        ];
        let lists = lists.into_iter().filter(|(_, items)| !items.is_empty());
        let lists = lists.map(|(title, items)| section(title, Tone::Busy, items));
        if task.state.is_pending() {
            // What was asked is always first.
            self.sections.splice(1..1, lists);
        } else {
            self.sections.extend(lists.map(Section::seldom));
        }
        self.fold();
    }

    pub(crate) fn after(mut self, before: Option<Self>) -> Self {
        self.before = before.map(Box::new);
        self
    }

    /// Nobody followed the task of these details meanwhile, so its results are read again under
    /// `number`.
    pub(crate) fn go_back(self, number: u64) -> Option<Self> {
        let mut before = *self.before?;
        before.reading.outdated(number);
        Some(before)
    }

    pub(crate) fn came_from(&self) -> Option<TaskId> {
        self.before.as_ref().map(|before| before.task)
    }
}

/// The color of its mark never says that this task needs the user.
fn related(other: &Task, now: Now<'_>, key: &str) -> Item {
    let state = sentence(other.state.words());
    let mark = match standing(other).0 {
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
    let name = say!("Task {id}", id = other.id);
    let opens = say!("{key} opens task {id}.", key, id = other.id);
    let text = format!("{}\n\n{why}\n\n{opens}", other.title());
    Item {
        mark: Some((mark, tone)),
        right: state,
        title: name.clone(),
        ..Item::new(
            ItemId::Related(other.id),
            format!("{name}  {}", other.title()),
            Show::Text(text),
        )
    }
}

/// `None` for an issue with a task, which is among the tasks.
fn blocker(blocker: &Blocker) -> Option<Item> {
    let (mark, tone, state) = match blocker.status {
        BlockerStatus::Task { .. } => return None,
        BlockerStatus::Open => ("·", Tone::Quiet, say!("Open", as "an issue")),
        BlockerStatus::Completed { .. } => ("✓", Tone::Good, say!("Closed", as "an issue")),
        BlockerStatus::NotPlanned => ("-", Tone::Quiet, say!("Not planned")),
        BlockerStatus::Unreadable { .. } => ("!", Tone::Quiet, say!("Not known")),
    };
    let issue = &blocker.issue;
    let text = format!("{blocker}\n\n{}", say!("No task is from this issue."));
    Some(Item {
        mark: Some((Mark::Still(mark), tone)),
        right: state.to_owned(),
        ..Item::new(
            ItemId::Blocker(issue.clone()),
            say!("Issue {issue}", issue),
            Show::Text(text),
        )
    })
}

pub(super) fn start(details: &TaskDetails) -> Option<Section> {
    let start = details.start.as_ref()?;
    let commit = &start.commit;
    let said = start.describe().unwrap_or_else(|| {
        let short = commit.get(..7).unwrap_or(commit);
        say!("{commit} without changes of other tasks", commit = short)
    });
    let title = say!("Where it started");
    let text = format!(
        "{}\n\n{commit}",
        say!("Its branch started at {said}.", said)
    );
    let item = Item {
        title: title.to_owned(),
        ..Item::new(ItemId::Start, sentence(&said), Show::Text(text))
    };
    Some(section(title, Tone::Busy, vec![item]))
}
