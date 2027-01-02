//! The tasks that Nook could not merge by itself, why, and when it tries that again.
//!
//! This is only in memory, so a daemon that starts tries at once. GitHub is told nothing new with
//! the same request, and keeps out who sends too many, so the times between two tries get longer.
//! The text of GitHub can be another one each time, so it says nothing about that.

use std::collections::HashMap;
use std::time::Duration;

use nook_protocol::text::one_line;
use tokio::sync::watch;
use tokio::time::Instant;

use super::{INTERVAL, detail_of};
use crate::Error;
use crate::records::task::{Task, TaskId};
use crate::repository::project::ProjectName;
use crate::service::protocol::TaskNotMerged;
use crate::service::scheduler::Scheduler;

const LONGEST_WAIT: Duration = Duration::from_hours(1);

#[derive(Debug, Default)]
pub(crate) struct Unmerged(HashMap<(ProjectName, TaskId), Tries>);

#[derive(Debug)]
struct Tries {
    /// With another commit, everything begins anew.
    commit: String,
    count: u32,
    why: String,
    next: Instant,
    /// Whether nothing but this keeps the task from the merge.
    is_shown: bool,
}

impl Unmerged {
    pub(crate) fn of(&self, project: &ProjectName) -> Vec<TaskNotMerged> {
        let of_project = self.0.iter();
        let of_project = of_project.filter(|((name, _), it)| name == project && it.is_shown);
        let told = of_project.map(|((_, task), tries)| TaskNotMerged {
            task: *task,
            commit: tries.commit.clone(),
            why: tries.why.clone(),
        });
        let mut told: Vec<_> = told.collect();
        told.sort_unstable_by_key(|told| told.task);
        told
    }

    fn why(&self, project: &ProjectName, task: &Task) -> Option<Box<str>> {
        let tries = self.0.get(&(project.clone(), task.id))?;
        let is_of = task.pull_request.as_ref()?.commit == tries.commit;
        (tries.is_shown && is_of).then(|| tries.why.as_str().into())
    }

    /// Returns whether that is another reason than the last time. Without `pauses`, this is no try
    /// that was in vain, and makes no wait longer.
    fn note(
        &mut self,
        project: &ProjectName,
        (id, commit): (TaskId, &str),
        why: String,
        pauses: bool,
        now: Instant,
    ) -> bool {
        let known = self.0.remove(&(project.clone(), id));
        let known = known.filter(|tries| tries.commit == commit);
        let count = known.as_ref().map_or(0, |tries| tries.count);
        let count = count.saturating_add(u32::from(pauses));
        let next = if pauses {
            let wait = INTERVAL.saturating_mul(2_u32.saturating_pow(count - 1));
            now + wait.min(LONGEST_WAIT)
        } else {
            known.as_ref().map_or(now, |tries| tries.next)
        };
        let is_new = known.is_none_or(|tries| tries.why != why);
        let commit = commit.to_owned();
        let tries = Tries {
            commit,
            count,
            why,
            next,
            is_shown: true,
        };
        self.0.insert((project.clone(), id), tries);
        is_new
    }
}

impl Scheduler {
    pub(crate) fn unmerged(&self) -> watch::Receiver<Unmerged> {
        self.0.unmerged.subscribe()
    }

    pub(in crate::service::scheduler) fn why_not_merged(
        &self,
        project: &ProjectName,
        task: &Task,
    ) -> Option<Box<str>> {
        self.0.unmerged.borrow().why(project, task)
    }

    /// Tells those who follow `project` if a person is told something else then.
    fn change_unmerged<T>(
        &self,
        project: &ProjectName,
        change: impl FnOnce(&mut Unmerged) -> T,
    ) -> T {
        let mut changed = None;
        self.0.unmerged.send_if_modified(|unmerged| {
            let before = unmerged.of(project);
            changed = Some(change(unmerged));
            unmerged.of(project) != before
        });
        changed.expect("the change is made at once")
    }

    pub(super) fn is_due_to_merge(&self, project: &ProjectName, task: &Task, now: Instant) -> bool {
        let unmerged = self.0.unmerged.borrow();
        let tries = unmerged.0.get(&(project.clone(), task.id));
        let commit = task.pull_request.as_ref().map(|it| &it.commit);
        tries.is_none_or(|tries| Some(&tries.commit) != commit || tries.next <= now)
    }

    pub(super) fn note_not_merged(
        &self,
        project: &ProjectName,
        task: &Task,
        why: &Error,
        now: Instant,
    ) {
        self.note_unmerged(project, task, why, true, now);
    }

    /// The next round can already find it gone.
    pub(super) fn note_not_merged_yet(&self, project: &ProjectName, task: &Task, why: &Error) {
        self.note_unmerged(project, task, why, false, Instant::now());
    }

    fn note_unmerged(
        &self,
        project: &ProjectName,
        task: &Task,
        why: &Error,
        pauses: bool,
        now: Instant,
    ) {
        let Some(pull_request) = &task.pull_request else {
            return;
        };
        let why = one_line(&detail_of(why));
        let of = (task.id, pull_request.commit.as_str());
        let is_new = self.change_unmerged(project, |unmerged| {
            unmerged.note(project, of, why.clone(), pauses, now)
        });
        if is_new {
            tracing::warn!(task = %task.id, error = why, "could not merge the pull request");
        }
    }

    /// The next try of an open task stays when it was to be, also if something else keeps the task
    /// from the merge meanwhile, such as one question to GitHub without an answer. Then only the
    /// reason is hidden: `tried` are the others.
    pub(super) fn keep_unmerged(&self, project: &ProjectName, tasks: &[Task], tried: &[TaskId]) {
        let commit_of = |id: &TaskId| {
            let task = tasks.iter().find(|task| task.id == *id)?;
            let pull_request = task.pull_request.as_ref()?;
            (!task.state.is_closed()).then_some(&pull_request.commit)
        };
        self.change_unmerged(project, |unmerged| {
            unmerged.0.retain(|(name, id), tries| {
                if name != project {
                    return true;
                }
                tries.is_shown = tried.contains(id);
                commit_of(id) == Some(&tries.commit)
            });
        });
    }

    /// What was in the way is gone, as far as anybody knows.
    pub(in crate::service::scheduler) fn try_merge_soon(&self, project: &ProjectName, id: TaskId) {
        self.change_unmerged(project, |unmerged| {
            unmerged.0.remove(&(project.clone(), id));
        });
    }
}

#[cfg(test)]
mod tests;
