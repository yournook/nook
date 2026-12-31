//! Which task starts next.
//!
//! Of the tasks that wait for nothing but a slot, it is the one with the highest priority,
//! and of these the one whose run was asked for first. A task takes over the highest
//! priority among those that wait for it, directly or through others, so that an urgent
//! task does not wait behind a low one. A task that may change the same files as one that runs
//! waits for more than a slot, see [`crate::hold`], so the next one that can start goes first.
//!
//! Only the priority that the user or the labels of its issue gave a task is recorded. The
//! rest is in [`Turn`] and comes from the other tasks, like
//! [what holds a task back](crate::dependency), so the event store, the daemon, and a client
//! that follows a project all say the same. `formal/Nook/Order.lean` has the same rule.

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

/// How much the user wants a task to start before others, from the lowest to the highest.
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
    /// How each one is written, from the lowest to the highest.
    pub const NAMES: &[&str] = <Self as strum::VariantNames>::VARIANTS;

    #[expect(clippy::trivially_copy_pass_by_ref, reason = "serde calls it so")]
    pub(crate) fn is_normal(&self) -> bool {
        *self == Self::Normal
    }
}

/// Who decides the priority of a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrioritySource {
    /// A person, also if they left it at the default.
    Person,
    /// The labels of its issue on GitHub. A label made the task, and no person has set its
    /// priority since.
    Labels,
}

/// The priority that a task took over, which is higher than its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakenOver {
    pub priority: Priority,
    /// The task that has this priority and waits for this one, directly or through others.
    pub from: TaskId,
}

/// Where a task that waits to start is among the others. Only `since` comes from an event of
/// the task itself, and `conflict`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    /// When its run was asked for. It has waited since, in Waiting or in Queued.
    #[serde(rename = "since_ms", with = "unix_millis")]
    pub since: SystemTime,
    /// Its place in the order in which the tasks start, from 1, if every task passes before
    /// the next one starts. So `same_files` does not change it. `None` if it waits for a task
    /// that has ended and is not done, directly or through others, for an issue without a
    /// task, until a `conflict` is solved, or for a person because
    /// [its pull request was closed](Task::is_left_in_the_queue), and if it waits for such a task.
    /// Nobody knows when that changes.
    pub place: Option<u32>,
    /// The priority that counts instead of its own, if a task that waits for it has a
    /// higher one.
    pub taken_over: Option<TakenOver>,
    /// The Dropped and Cleaned tasks that it waits for, directly or through others. It does
    /// not start unless a person does something, so it needs them if there are any.
    pub stuck_behind: Vec<Holder>,
    /// Why it waits although every task that it needs is done: their changes conflict. It
    /// starts by itself once a person has solved that.
    pub conflict: Option<Box<StartConflict>>,
    /// The tasks that run and may change the same files, by what the user named as their
    /// scopes. A queued task does not start before they have ended, and those behind it that
    /// can start go first. A task in Waiting has none, and neither has a conversation.
    pub same_files: Vec<TaskId>,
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
        }
    }

    /// Why the task does not start although it may be its turn, if tasks run that may change
    /// the same files.
    #[must_use]
    pub fn same_files_hold(&self) -> Option<Hold> {
        (!self.same_files.is_empty()).then(|| Hold::SameFiles(self.same_files.clone()))
    }

    /// The conflict that a person has to solve now, for a task that `held_back_by` holds
    /// back. While one of the tasks in it runs again, somebody already does.
    #[must_use]
    pub fn open_conflict(&self, held_back_by: &[Holder]) -> Option<&StartConflict> {
        { self.conflict.as_deref() }.filter(|_| held_back_by.is_empty())
    }
}

/// What the user changes about a task that waits to start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reschedule {
    /// Its new priority, or `None` to keep the one that it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
    /// The tasks that it waits for from now on too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<TaskId>,
    /// The tasks that it does not wait for anymore.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_after: Vec<TaskId>,
    /// The name of the agent that it starts with, or `None` to keep the one that it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

impl Reschedule {
    /// How `task` is after the change.
    ///
    /// # Errors
    ///
    /// Fails if the task does not wait to start, and if it does not need a task that is to
    /// be taken away.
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

/// The task that starts next, and why it has not started yet: the first one that no task with
/// the same files holds back, or the first of all if they all are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Next {
    pub task: TaskId,
    pub reason: String,
}

/// What decides between two tasks that may start: the smaller one is first. The ID does not
/// tell which one has waited longer, because a retry asks for a run of an old task.
#[must_use]
pub fn rank(task: &Task) -> impl Ord + use<> {
    (Reverse(task.effective_priority()), task.run_event)
}

/// Finds out for each of `tasks` what holds it back and when it is its turn, after the state
/// of one, its priority, or what it waits for has changed.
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

/// The priorities that tasks take over. Those of the most urgent tasks are handed on first,
/// so the first one that gets to a task is the highest.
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

/// The Dropped and Cleaned tasks that `task` waits for, directly or through others that wait.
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

/// The tasks that start by themselves, in that order, see [`Turn::place`].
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
