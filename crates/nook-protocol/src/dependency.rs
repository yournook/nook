//! What a task needs before it starts: other tasks that have to be done, and issues on GitHub
//! that have to be closed.
//!
//! The user names tasks, and GitHub says which issues block that of the task. Both are
//! recorded apart from each other, so that following GitHub never takes away what a person
//! added. What holds a task back comes from the states of the other tasks whenever somebody
//! asks, so it is never out of date.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::issue::known::IssueRef;
use crate::task::{Task, TaskId, TaskState};
use crate::text::one_line;

/// An issue on GitHub that blocks the issue of a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blocker {
    /// The issue.
    #[serde(flatten)]
    pub issue: IssueRef,
    /// What the task has to wait for because of it.
    #[serde(flatten)]
    pub status: BlockerStatus,
}

/// What became of a [`Blocker`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BlockerStatus {
    /// It has a task, which has to be done.
    Task {
        /// That task.
        task: TaskId,
    },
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
    Unreadable {
        /// Why not.
        why: String,
    },
}

impl Blocker {
    /// The task that has to be done, if the issue has one.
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

    /// Whether it was closed as not planned, so that a person has to decide.
    #[must_use]
    pub fn is_not_planned(&self) -> bool {
        self.status == BlockerStatus::NotPlanned
    }
}

/// Names the issue with its status: `#5 (open)`. It is safe to print, although the status can
/// be the text of an error from GitHub.
impl fmt::Display for Blocker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let status = match &self.status {
            BlockerStatus::Task { task } => &format!("task {task}"),
            BlockerStatus::Open => "open",
            BlockerStatus::Completed { .. } => "closed",
            BlockerStatus::NotPlanned => "closed as not planned",
            BlockerStatus::Unreadable { why } => &one_line(why),
        };
        write!(f, "{} ({status})", self.issue)
    }
}

/// The tasks that one needs for which the user named those in `after`, and whose issue
/// `blocked_by` blocks.
pub fn needs(after: &[TaskId], blocked_by: &[Blocker]) -> Vec<TaskId> {
    let mut needs = after.to_vec();
    for task in blocked_by.iter().filter_map(Blocker::task) {
        if !needs.contains(&task) {
            needs.push(task);
        }
    }
    needs
}

/// The issue in `blocked_by` because of which one waits for `task`, if GitHub says that it
/// does.
#[must_use]
pub fn issue_of(task: TaskId, blocked_by: &[Blocker]) -> Option<&IssueRef> {
    let mut blockers = blocked_by.iter();
    let blocker = blockers.find(|blocker| blocker.task() == Some(task));
    blocker.map(|blocker| &blocker.issue)
}

impl Task {
    /// The tasks that have to be done before this one starts, whoever said so.
    #[must_use]
    pub fn needs(&self) -> Vec<TaskId> {
        needs(&self.after, &self.blocked_by)
    }

    /// Whether an issue without a task holds it back.
    pub(crate) fn waits_for_issue(&self) -> bool {
        self.blocked_by.iter().any(Blocker::holds)
    }

    /// Whether what blocks its issue on GitHub still changes what it waits for. That is so
    /// until its first run, and for one that was dropped before that and is to run now.
    #[must_use]
    pub fn follows_blockers(&self) -> bool {
        self.by_label && (self.never_ran() || self.state.is_pending() && self.waits_for_issue())
    }

    /// Whether it waits for an issue that was closed as not planned, so that it needs a
    /// person.
    #[must_use]
    pub fn waits_for_not_planned(&self) -> bool {
        self.state == TaskState::Waiting && self.blocked_by.iter().any(Blocker::is_not_planned)
    }
}

/// A task that is not done, so that one that needs it does not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holder {
    /// The task that is not done.
    pub task: TaskId,
    /// The state that it is in.
    pub state: TaskState,
}

impl Holder {
    /// Names it with its state, and with its issue if that is why somebody waits for it.
    fn describe(&self, blocked_by: &[Blocker]) -> String {
        let state = self.state.words();
        // Every other state can still lead to Passed.
        let never = if self.state == TaskState::Cleaned {
            ", so it never passes"
        } else {
            ""
        };
        let from = issue_of(self.task, blocked_by)
            .map_or_else(String::new, |issue| format!(", {issue} on GitHub"));
        format!("task {} ({state}{never}{from})", self.task)
    }
}

/// Names it with its state: `task 12 (failed)`.
impl fmt::Display for Holder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.describe(&[]))
    }
}

/// Those of `tasks` that the task `id`, or a new one, can wait for. A closed one is only among them
/// if the task waits for it `already`, because there is nothing to wait for.
pub fn to_wait_for<'a>(
    tasks: impl Iterator<Item = &'a Task>,
    id: Option<TaskId>,
    already: impl Fn(TaskId) -> bool,
) -> impl Iterator<Item = &'a Task> {
    tasks.filter(move |it| Some(it.id) != id && (!it.state.is_closed() || already(it.id)))
}

/// Those of the tasks in `after` that are not done, in the same order. A task without a
/// state is one that cannot be read, so it counts as one that went wrong.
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

/// Says what a task waits for that `holders` hold back and whose issue `blocked_by` blocks,
/// such as `waits for task 12 (failed), task 13 (running, #4 on GitHub), #5 (open)`. It is
/// safe to print, as [`Blocker`] is.
#[must_use]
pub fn describe(holders: &[Holder], blocked_by: &[Blocker]) -> String {
    let tasks = holders.iter().map(|holder| holder.describe(blocked_by));
    let issues = { blocked_by.iter() }.filter(|blocker| blocker.holds());
    let all: Vec<String> = tasks.chain(issues.map(ToString::to_string)).collect();
    format!("waits for {}", all.join(", "))
}

/// Says the same, and which tasks in `stuck_behind` the user gave up that only others wait
/// for: `waits for task 2 (waiting), stuck behind task 1 (dropped)`.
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
    format!("{text}, stuck behind {}", others.join(", "))
}

/// The circle of tasks or issues that there would be if `id` needed those in `after`, from
/// `id` on, each one before one that it needs. `needs_of` gives what another one needs.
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

/// Says which tasks would wait for each other if `id` needed those in `after`, or returns
/// `None` if there would be no circle. `needs_of` gives what another task needs.
pub fn circle_of_tasks(
    id: TaskId,
    after: &[TaskId],
    needs_of: impl Fn(TaskId) -> Vec<TaskId>,
) -> Option<String> {
    let circle = circle(id, after, needs_of)?;
    Some(describe_circle(&circle, |id| format!("task {id}")))
}

/// Says who needs whom in `circle`: `task 1 needs task 2 needs task 1`. `name` names each.
pub fn describe_circle<T: Copy>(circle: &[T], name: impl Fn(T) -> String) -> String {
    let around = circle.iter().chain(circle.first());
    let names: Vec<String> = around.map(|&one| name(one)).collect();
    names.join(" needs ")
}

#[cfg(test)]
mod tests;
