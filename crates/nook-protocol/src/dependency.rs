//! What a task needs before it starts: other tasks that have to be done, and issues on GitHub that
//! have to be closed.
//!
//! Both are recorded apart from each other, so that following GitHub never takes away what a person
//! added. What holds a task back comes from the states of the other tasks whenever somebody asks,
//! so it is never out of date.

use std::collections::BTreeSet;
use std::fmt;

use nook_words::{list, say};
use serde::{Deserialize, Serialize};

use crate::issue::known::IssueRef;
use crate::task::{Task, TaskId, TaskState};
use crate::text::one_line;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blocker {
    #[serde(flatten)]
    pub issue: IssueRef,
    #[serde(flatten)]
    pub status: BlockerStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BlockerStatus {
    /// It has a task, which has to be done.
    Task { task: TaskId },
    /// It has no task and is open.
    Open,
    /// It has no task and was closed as completed.
    Completed {
        /// The last commit of the base branch on GitHub after that, which has its change.
        /// `None` if the issue is in another repository, or if GitHub has no such branch.
        base_commit: Option<String>,
    },
    /// It has no task and was closed as not planned, so a person has to decide.
    NotPlanned,
    /// GitHub does not say what became of it.
    Unreadable { why: String },
}

impl Blocker {
    pub(crate) fn task(&self) -> Option<TaskId> {
        match self.status {
            BlockerStatus::Task { task } => Some(task),
            _ => None,
        }
    }

    /// Whether it holds a task back, whatever the other tasks do.
    #[must_use]
    pub fn holds(&self) -> bool {
        !matches!(
            self.status,
            BlockerStatus::Task { .. } | BlockerStatus::Completed { .. }
        )
    }

    #[must_use]
    pub fn is_not_planned(&self) -> bool {
        self.status == BlockerStatus::NotPlanned
    }
}

/// This is safe to print, although the status can be the text of an error from GitHub.
impl fmt::Display for Blocker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let status = match &self.status {
            BlockerStatus::Task { task } => &say!("task {id}", id = task),
            BlockerStatus::Open => say!("open"),
            BlockerStatus::Completed { .. } => say!("closed"),
            BlockerStatus::NotPlanned => say!("closed as not planned"),
            BlockerStatus::Unreadable { why } => &one_line(why),
        };
        write!(f, "{} ({status})", self.issue)
    }
}

pub fn needs(after: &[TaskId], blocked_by: &[Blocker]) -> Vec<TaskId> {
    let mut needs = after.to_vec();
    for task in blocked_by.iter().filter_map(Blocker::task) {
        if !needs.contains(&task) {
            needs.push(task);
        }
    }
    needs
}

#[must_use]
pub fn issue_of(task: TaskId, blocked_by: &[Blocker]) -> Option<&IssueRef> {
    let mut blockers = blocked_by.iter();
    let blocker = blockers.find(|blocker| blocker.task() == Some(task));
    blocker.map(|blocker| &blocker.issue)
}

impl Task {
    #[must_use]
    pub fn needs(&self) -> Vec<TaskId> {
        needs(&self.after, &self.blocked_by)
    }

    pub(crate) fn waits_for_issue(&self) -> bool {
        self.blocked_by.iter().any(Blocker::holds)
    }

    /// This is so until the first run of the task, and for one that was dropped before that and is
    /// to run now.
    #[must_use]
    pub fn follows_blockers(&self) -> bool {
        self.by_label && (self.never_ran() || self.state.is_pending() && self.waits_for_issue())
    }

    #[must_use]
    pub fn waits_for_not_planned(&self) -> bool {
        self.state == TaskState::Waiting && self.blocked_by.iter().any(Blocker::is_not_planned)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holder {
    pub task: TaskId,
    pub state: TaskState,
}

impl Holder {
    fn describe(&self, blocked_by: &[Blocker]) -> String {
        let (id, state) = (self.task, self.state.words());
        // Every other state can still lead to Passed.
        let never = self.state == TaskState::Cleaned;
        let never = never.then(|| say!("so it never passes").to_owned());
        let issue = issue_of(self.task, blocked_by);
        let from = issue.map(|issue| say!("{issue} on GitHub", issue));
        let about = [Some(state.to_owned()), never, from];
        format!(
            "{} ({})",
            say!("task {id}", id),
            list(about.into_iter().flatten())
        )
    }
}

impl fmt::Display for Holder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.describe(&[]))
    }
}

/// A closed task is only there if the task waits for it `already`, because there is nothing to wait
/// for.
pub fn to_wait_for<'a>(
    tasks: impl Iterator<Item = &'a Task>,
    id: Option<TaskId>,
    already: impl Fn(TaskId) -> bool,
) -> impl Iterator<Item = &'a Task> {
    tasks.filter(move |it| Some(it.id) != id && (!it.state.is_closed() || already(it.id)))
}

/// A task without a state is one that cannot be read, so it counts as one that went wrong.
pub fn holders(
    after: &[TaskId],
    state_of: impl Fn(TaskId) -> Option<TaskState>,
) -> impl Iterator<Item = Holder> {
    after
        .iter()
        .map(move |&task| Holder {
            task,
            state: state_of(task).unwrap_or(TaskState::Error),
        })
        .filter(|holder| !holder.state.is_done())
}

/// Such as `waits for task 12 (failed), task 13 (running, #4 on GitHub), #5 (open)`. It is safe to
/// print, as [`Blocker`] is.
#[must_use]
pub fn describe(holders: &[Holder], blocked_by: &[Blocker]) -> String {
    let tasks = holders.iter().map(|holder| holder.describe(blocked_by));
    let issues = { blocked_by.iter() }.filter(|blocker| blocker.holds());
    let all = tasks.chain(issues.map(ToString::to_string));
    say!("waits for {tasks}", tasks = list(all))
}

/// The user gave up the tasks in `stuck_behind`: `waits for task 2 (waiting), stuck behind task 1
/// (dropped)`.
#[must_use]
pub fn describe_stuck(
    holders: &[Holder],
    blocked_by: &[Blocker],
    stuck_behind: &[Holder],
) -> String {
    let others = { stuck_behind.iter() }.filter(|holder| !holders.contains(holder));
    let others: Vec<String> = others.map(|holder| holder.describe(&[])).collect();
    let text = describe(holders, blocked_by);
    if others.is_empty() {
        return text;
    }
    say!("{text}, stuck behind {tasks}", text, tasks = list(others))
}

/// The circle begins with `id`, and each one is before one that it needs. `needs_of` gives what
/// another one needs.
#[allow(clippy::missing_panics_doc, reason = "no path is empty")]
pub fn circle<T: Copy + Ord>(id: T, after: &[T], needs_of: impl Fn(T) -> Vec<T>) -> Option<Vec<T>> {
    let mut seen = BTreeSet::new();
    let mut paths: Vec<Vec<T>> = after.iter().map(|&other| vec![id, other]).collect();
    while let Some(mut path) = paths.pop() {
        let last = *path.last().expect("a path is not empty");
        if last == id {
            path.pop();
            return Some(path);
        }
        if seen.insert(last) {
            let longer = |&next| [path.as_slice(), &[next]].concat();
            paths.extend(needs_of(last).iter().map(longer));
        }
    }
    None
}

/// This is `None` if there would be no circle.
pub fn circle_of_tasks(
    id: TaskId,
    after: &[TaskId],
    needs_of: impl Fn(TaskId) -> Vec<TaskId>,
) -> Option<String> {
    let circle = circle(id, after, needs_of)?;
    Some(describe_circle(&circle, |id| format!("task {id}")))
}

/// Such as `task 1 needs task 2 needs task 1`.
pub fn describe_circle<T: Copy>(circle: &[T], name: impl Fn(T) -> String) -> String {
    let around = circle.iter().chain(circle.first());
    let names: Vec<String> = around.map(|&one| name(one)).collect();
    names.join(" needs ")
}

#[cfg(test)]
mod tests;
