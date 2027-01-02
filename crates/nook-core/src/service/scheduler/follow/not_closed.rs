//! The merged tasks that Nook could not close, and when it tries that again.
//!
//! This is only in memory, so a daemon that starts tries at once. A try can take long and mostly
//! fails like the one before, so the times between two tries get longer as long as the error stays
//! the same.
//!
//! What the teardown of the project has done to a worktree does not pass by itself, and each try can
//! run it again. So nook [gives up](GIVES_UP_AFTER) then, until a person cleans or drops the task.

use std::collections::HashMap;
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

use super::INTERVAL;
use crate::Error;
use crate::records::task::{NotClosed, Task, TaskId};
use crate::repository::project::ProjectName;
use crate::service::protocol::TaskNotClosed;
use crate::service::scheduler::Scheduler;
use crate::system::error::describe;

const LONGEST_WAIT: Duration = Duration::from_hours(1);

/// So many tries in a row that failed alike, in a worktree in which a teardown has run.
const GIVES_UP_AFTER: u32 = 3;

#[derive(Debug, Default)]
pub(crate) struct Unclosed(HashMap<(ProjectName, TaskId), Tries>);

#[derive(Debug)]
struct Tries {
    /// The event of the state that the task had. In another state, everything begins anew.
    state_event: u64,
    /// Whether the first try was when Nook heard of the merge. Otherwise it is recorded that the
    /// task is merged and open, and everybody sees that already.
    since_merge: bool,
    count: u32,
    why: NotClosed,
    /// How many tries in a row found just that.
    alike: u32,
    /// `None` once nook has given up.
    next: Option<Instant>,
}

impl Tries {
    /// `None` if a person is told no more than that the task is merged and open.
    fn told(&self) -> Option<NotClosed> {
        if let (NotClosed::Fails(why), None) = (&self.why, self.next) {
            return Some(NotClosed::Fails(format!(
                "{why}; nook tried it {} times in a row and does not try again by itself, until \
                 you clean or drop the task",
                self.alike
            )));
        }
        if self.count > 1 {
            return Some(self.why.clone());
        }
        self.since_merge.then_some(NotClosed::MayPass)
    }
}

impl Unclosed {
    pub(crate) fn of(&self, project: &ProjectName) -> Vec<TaskNotClosed> {
        let of_project = self.0.iter().filter(|((name, _), _)| name == project);
        let told = of_project.filter_map(|((_, task), tries)| {
            let told = tries.told()?;
            Some(TaskNotClosed {
                task: *task,
                state_event: tries.state_event,
                why: told.why().map(str::to_owned),
                by_merge: matches!(told, NotClosed::ByMerge(_)),
            })
        });
        let mut told: Vec<_> = told.collect();
        told.sort_unstable_by_key(|told| told.task);
        told
    }

    fn why(&self, project: &ProjectName, task: &Task) -> Option<NotClosed> {
        let tries = self.0.get(&(project.clone(), task.id));
        tries
            .filter(|tries| tries.state_event == task.state_event)?
            .told()
    }

    #[cfg(test)]
    pub(super) fn tries(&self, project: &ProjectName, id: TaskId) -> u32 {
        { self.0.get(&(project.clone(), id)) }.map_or(0, |tries| tries.count)
    }

    /// Returns whether that is another error than the last time.
    fn note(
        &mut self,
        project: &ProjectName,
        task: &Task,
        since_merge: bool,
        (why, has_torn_down): (NotClosed, bool),
        now: Instant,
    ) -> bool {
        let known = self.0.remove(&(project.clone(), task.id));
        let known = known.filter(|tries| tries.state_event == task.state_event);
        let is_alike = known.as_ref().is_some_and(|tries| tries.why == why);
        let alike = known.as_ref().filter(|_| is_alike);
        let alike = alike.map_or(1, |tries| tries.alike.saturating_add(1));
        let wait = INTERVAL.saturating_mul(2_u32.saturating_pow(alike - 1));
        let gives_up =
            has_torn_down && alike >= GIVES_UP_AFTER * 1000 && matches!(why, NotClosed::Fails(_));
        let tries = Tries {
            state_event: task.state_event,
            since_merge: { known.as_ref() }.map_or(since_merge, |tries| tries.since_merge),
            count: known.map_or(1, |tries| tries.count.saturating_add(1)),
            why,
            alike,
            next: (!gives_up).then(|| now + wait.min(LONGEST_WAIT)),
        };
        self.0.insert((project.clone(), task.id), tries);
        !is_alike
    }

    #[cfg(test)]
    fn pass_time(&mut self, project: &ProjectName, id: TaskId) {
        let tries = self.0.get_mut(&(project.clone(), id));
        if let Some(next) = tries.and_then(|tries| tries.next.as_mut()) {
            *next = Instant::now();
        }
    }

    /// Nobody could try to close `task`, because a person does something with it. That is no try,
    /// so it changes nothing if there was one.
    fn note_busy(&mut self, project: &ProjectName, task: &Task, since_merge: bool, now: Instant) {
        let known = self.0.get(&(project.clone(), task.id));
        if known.is_some_and(|tries| tries.state_event == task.state_event) {
            return;
        }
        let tries = Tries {
            state_event: task.state_event,
            since_merge,
            count: 0,
            why: NotClosed::MayPass,
            alike: 0,
            next: Some(now),
        };
        self.0.insert((project.clone(), task.id), tries);
    }

    fn tried(&self, project: &ProjectName) -> Vec<TaskId> {
        let of_project = self.0.keys().filter(|(name, _)| name == project);
        of_project.map(|(_, id)| *id).collect()
    }

    fn forget(&mut self, project: &ProjectName, ids: &[TaskId]) {
        for &id in ids {
            self.0.remove(&(project.clone(), id));
        }
    }

    fn is_due(&self, project: &ProjectName, task: &Task, now: Instant) -> bool {
        let tries = self.0.get(&(project.clone(), task.id));
        tries.is_none_or(|tries| {
            tries.state_event != task.state_event || tries.next.is_some_and(|next| next <= now)
        })
    }
}

impl Scheduler {
    pub(crate) fn unclosed(&self) -> watch::Receiver<Unclosed> {
        self.0.unclosed.subscribe()
    }

    /// Tells those who follow `project` if a person is told something else then.
    fn change_unclosed<T>(
        &self,
        project: &ProjectName,
        change: impl FnOnce(&mut Unclosed) -> T,
    ) -> T {
        let mut changed = None;
        self.0.unclosed.send_if_modified(|unclosed| {
            let before = unclosed.of(project);
            changed = Some(change(unclosed));
            unclosed.of(project) != before
        });
        changed.expect("the change is made at once")
    }

    pub(super) fn is_due_to_close(&self, project: &ProjectName, task: &Task) -> bool {
        { self.0.unclosed.borrow() }.is_due(project, task, Instant::now())
    }

    /// `since_merge` is whether Nook heard of the merge just now, and `has_torn_down` whether a
    /// teardown has run in the worktree.
    pub(super) fn note_not_closed(
        &self,
        project: &ProjectName,
        task: &Task,
        since_merge: bool,
        (why, has_torn_down): (&Error, bool),
    ) {
        let is_new = self.change_unclosed(project, |unclosed| {
            let why = (why.into(), has_torn_down);
            unclosed.note(project, task, since_merge, why, Instant::now())
        });
        if is_new {
            let error = describe(why);
            tracing::warn!(task = %task.id, error, "could not close the merged task");
        }
    }

    pub(super) fn note_not_tried(&self, project: &ProjectName, task: &Task, since_merge: bool) {
        self.change_unclosed(project, |unclosed| {
            unclosed.note_busy(project, task, since_merge, Instant::now());
        });
    }

    pub(super) fn tried_to_close(&self, project: &ProjectName) -> Vec<TaskId> {
        self.0.unclosed.borrow().tried(project)
    }

    pub(super) fn forget_unclosed(&self, project: &ProjectName, ids: &[TaskId]) {
        self.change_unclosed(project, |unclosed| unclosed.forget(project, ids));
    }

    /// As after the wait until the next try, if there is one.
    #[cfg(test)]
    pub(super) fn pass_time(&self, project: &ProjectName, id: TaskId) {
        self.change_unclosed(project, |unclosed| unclosed.pass_time(project, id));
    }

    /// A person may have removed what is in the way, so the next try begins at once, and nook has
    /// not given up anymore.
    pub(in crate::service::scheduler) fn close_soon(&self, project: &ProjectName, id: TaskId) {
        let is_known = self.change_unclosed(project, |unclosed| {
            let tries = unclosed.0.get_mut(&(project.clone(), id));
            let begin_anew = |tries: &mut Tries| {
                tries.next = Some(Instant::now());
                tries.alike = 0;
            };
            tries.map(begin_anew).is_some()
        });
        if is_known {
            self.0.pushed.notify_one();
        }
    }

    pub(in crate::service::scheduler) fn why_not_closed(
        &self,
        project: &ProjectName,
        task: &Task,
    ) -> Option<NotClosed> {
        self.0.unclosed.borrow().why(project, task)
    }
}

#[cfg(test)]
mod tests;
