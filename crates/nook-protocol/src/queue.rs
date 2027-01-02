//! Which task starts next: of those that wait for nothing but a slot, the one with the highest
//! priority, and of these the one whose run was asked for first. A task takes over the highest
//! priority among those that wait for it, directly or through others, so that an urgent task does
//! not wait behind a low one.
//!
//! Only the priority that the user or the labels of its issue gave a task is recorded. The rest
//! comes from the other tasks, so the event store, the daemon, and a client that follows a project
//! all say the same. `formal/Nook/Order.lean` has the same rule.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::dependency::{self, Holder, issue_of};
use crate::event::{Rescheduled, StartConflict, unix_millis};
use crate::hold::{self, Hold};
use crate::task::{Task, TaskId, TaskState};

pub(crate) mod event;

/// From the lowest to the highest.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    strum::Display,
    strum::EnumString,
    strum::VariantNames,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Priority {
    Low,
    #[default]
    Normal,
    Urgent,
}

impl Priority {
    pub const NAMES: &[&str] = <Self as strum::VariantNames>::VARIANTS;

    #[expect(clippy::trivially_copy_pass_by_ref, reason = "serde calls it so")]
    pub(crate) fn is_normal(&self) -> bool {
        *self == Self::Normal
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrioritySource {
    /// A person, also if they left it at the default.
    Person,
    /// A label made the task, and no person has set its priority since.
    Labels,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakenOver {
    pub priority: Priority,
    /// It waits for this one, directly or through others.
    pub from: TaskId,
}

/// Only `since` and `conflict` come from an event of the task itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    /// When its run was asked for. It has waited since.
    #[serde(rename = "since_ms", with = "unix_millis")]
    pub since: SystemTime,
    /// Its place in the order in which the tasks start, from 1, if every task passes before the
    /// next one starts. `None` if nobody knows when it can start, for example because it waits for
    /// a task that has ended and is not done.
    pub place: Option<u32>,
    /// It counts instead of its own, if a task that waits for it has a higher one.
    pub taken_over: Option<TakenOver>,
    /// The Dropped and Cleaned tasks that it waits for, directly or through others. It does not
    /// start unless a person does something.
    pub stuck_behind: Vec<Holder>,
    /// The changes of the tasks that it needs conflict. It starts by itself once a person has
    /// solved that.
    pub conflict: Option<Box<StartConflict>>,
    /// The tasks that run and may change the same files, by their scopes. A queued task does not
    /// start before they have ended, and those behind it that can start go first.
    pub same_files: Vec<TaskId>,
    /// The process group of a [teardown](Hold::Teardown) that holds back a queued task. Only the
    /// daemon looks for it, so no event says it.
    #[serde(default)]
    pub teardown_group: Option<u32>,
}

impl Turn {
    #[must_use]
    pub fn new(since: SystemTime) -> Self {
        Self {
            since,
            place: None,
            taken_over: None,
            stuck_behind: Vec::new(),
            conflict: None,
            same_files: Vec::new(),
            teardown_group: None,
        }
    }

    /// What holds back only this queued task, so that others start before it.
    #[must_use]
    pub fn own_hold(&self) -> Option<Hold> {
        let teardown = self.teardown_group.map(|group| Hold::Teardown { group });
        let same_files = || Hold::SameFiles(self.same_files.clone());
        { (!self.same_files.is_empty()).then(same_files) }.or(teardown)
    }

    /// While one of the tasks in the conflict runs again, somebody already solves it.
    #[must_use]
    pub fn open_conflict(&self, held_back_by: &[Holder]) -> Option<&StartConflict> {
        { self.conflict.as_deref() }.filter(|_| held_back_by.is_empty())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reschedule {
    /// `None` keeps the one that it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<TaskId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_after: Vec<TaskId>,
    /// `None` keeps the one that it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

impl Reschedule {
    pub fn of(&self, task: &Task) -> Result<Rescheduled, Error> {
        if !task.state.is_pending() {
            return Err(Error::other(format!(
                "task {} is {}; only a waiting or queued task can be changed",
                task.id,
                task.state.words()
            )));
        }
        if let Some(&on) = { self.not_after.iter() }.find(|on| !task.after.contains(on)) {
            let id = task.id;
            return Err(Error::other(match issue_of(on, &task.blocked_by) {
                Some(issue) => format!(
                    "task {id} waits for task {on} because {issue} blocks its issue; remove that \
                     on GitHub"
                ),
                None => format!("task {id} does not wait for task {on}"),
            }));
        }
        let kept = { task.after.iter() }.filter(|on| !self.not_after.contains(on));
        let after: BTreeSet<_> = kept.chain(&self.after).copied().collect();
        Ok(Rescheduled {
            priority: self.priority.unwrap_or(task.priority),
            after: after.into_iter().collect(),
            sets_priority: self.priority.is_some(),
            agent: self.agent.clone(),
        })
    }
}

/// The first task that nothing [of its own](Turn::own_hold) holds back, or the first of all if each
/// has something.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Next {
    pub task: TaskId,
    pub reason: String,
}

/// The smaller one is first. The ID does not tell which one has waited longer, because a retry asks
/// for a run of an old task.
#[must_use]
pub fn rank(task: &Task) -> impl Ord + use<> {
    (Reverse(task.effective_priority()), task.run_event)
}

/// Needed after the state of one of `tasks`, its priority, or what it waits for has changed.
pub fn arrange(tasks: &mut BTreeMap<TaskId, Task>) {
    let states: BTreeMap<_, _> = tasks.iter().map(|(&id, task)| (id, task.state)).collect();
    let taken_over = taken_over(tasks);
    let mut stuck: BTreeMap<_, _> = { tasks.values() }
        .filter(|task| task.state == TaskState::Waiting)
        .map(|task| (task.id, stuck_behind(tasks, task)))
        .collect();
    // Few run, and each queued task looks at them.
    let active: Vec<_> = { tasks.values() }
        .filter(|task| task.state.is_active())
        .collect();
    let mut same_files: BTreeMap<_, _> = { tasks.values() }
        .filter(|task| task.state == TaskState::Queued && !task.talks)
        .map(|task| {
            (
                task.id,
                hold::same_files(active.iter().copied(), &task.scope),
            )
        })
        .collect();
    for task in tasks.values_mut() {
        if task.state == TaskState::Waiting {
            let state_of = |id| states.get(&id).copied();
            task.held_back_by = dependency::holders(&task.needs(), state_of).collect();
        }
        if let Some(turn) = &mut task.turn {
            turn.place = None;
            turn.taken_over = taken_over.get(&task.id).copied();
            turn.stuck_behind = stuck.remove(&task.id).unwrap_or_default();
            turn.same_files = same_files.remove(&task.id).unwrap_or_default();
        }
    }
    for (place, id) in (1..).zip(order(tasks)) {
        if let Some(turn) = tasks.get_mut(&id).and_then(|task| task.turn.as_mut()) {
            turn.place = Some(place);
        }
    }
}

/// Those of the most urgent tasks are handed on first, so the first one that gets to a task is the
/// highest.
fn taken_over(tasks: &BTreeMap<TaskId, Task>) -> BTreeMap<TaskId, TakenOver> {
    let is_waiting = |task: &&Task| task.state == TaskState::Waiting;
    let mut waiting: Vec<_> = tasks.values().filter(is_waiting).collect();
    waiting.sort_by_key(|task| Reverse(task.priority));
    let (mut seen, mut taken_over) = (BTreeSet::new(), BTreeMap::new());
    for from in waiting {
        let mut next = vec![from];
        while let Some(task) = next.pop() {
            for on in task.needs().iter().filter_map(|on| tasks.get(on)) {
                if !seen.insert(on.id) {
                    continue;
                }
                if on.priority < from.priority {
                    let (priority, from) = (from.priority, from.id);
                    taken_over.insert(on.id, TakenOver { priority, from });
                }
                next.extend(Some(on).filter(is_waiting));
            }
        }
    }
    taken_over
}

fn stuck_behind(tasks: &BTreeMap<TaskId, Task>, task: &Task) -> Vec<Holder> {
    let (mut seen, mut next) = (BTreeMap::new(), vec![task]);
    while let Some(task) = next.pop() {
        for on in task.needs().iter().filter_map(|on| tasks.get(on)) {
            let is_new = seen.insert(on.id, on.state).is_none();
            if is_new && on.state == TaskState::Waiting {
                next.push(on);
            }
        }
    }
    seen.into_iter()
        .map(|(task, state)| Holder { task, state })
        .filter(|holder| holder.state.is_given_up())
        .collect()
}

fn order(tasks: &BTreeMap<TaskId, Task>) -> Vec<TaskId> {
    let pending = { tasks.values() }.filter(|task| {
        task.state.is_pending()
            && task.conflict().is_none()
            && !task.waits_for_issue()
            && !task.is_left_in_the_queue()
    });
    let mut open: Vec<_> = pending.collect();
    open.sort_by_key(|task| rank(task));
    let (mut order, mut before) = (Vec::new(), BTreeSet::new());
    loop {
        let passes_before = |on: &TaskId| {
            let state = tasks.get(on).map(|task| task.state);
            before.contains(on) || state.is_some_and(|it| it.is_done() || it.is_active())
        };
        let next = open
            .iter()
            .position(|task| task.needs().iter().all(passes_before));
        let Some(next) = next else {
            return order;
        };
        let next = open.remove(next).id;
        before.insert(next);
        order.push(next);
    }
}

#[cfg(test)]
mod tests;
