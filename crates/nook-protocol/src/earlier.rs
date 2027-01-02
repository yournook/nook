//! Which tasks have to be kept in step with the earlier ones whose changes they started from.

use std::collections::{BTreeMap, BTreeSet};
use std::{iter, mem};

use nook_words::{Language, and, say, with_language};
use serde::{Deserialize, Serialize};

use crate::event::PushFailed;
use crate::pull_request::{PullRequestState, lacks_commit};
use crate::task::{Task, TaskId, TaskState};

use event::{BuiltOn, Taken, UpdateConflict};

pub mod event;

/// An earlier task whose changes the branch of a task has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Earlier {
    pub task: TaskId,
    /// Once a person approves the task, this is the commit that the earlier task had then, because
    /// they decided that the task is right with it.
    pub had: Option<String>,
    /// This is `None` if it has changed nothing.
    pub now: Option<String>,
    /// The state is Merged only once GitHub has named the commit of the base branch that has the
    /// changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<TaskState>,
}

impl Earlier {
    #[must_use]
    pub fn is_merged(&self) -> bool {
        self.closed == Some(TaskState::Merged)
    }

    #[must_use]
    pub fn has_changed(&self) -> bool {
        self.now != self.had
    }

    #[must_use]
    pub fn change(&self) -> String {
        let short = |commit: &Option<String>| match commit {
            Some(commit) => say!("commit {hash}", hash = commit.get(..8).unwrap_or(commit)),
            None => say!("no changes").to_owned(),
        };
        say!(
            "task {id} has {now} now, and this one has its {had}",
            id = self.task,
            now = short(&self.now),
            had = short(&self.had)
        )
    }
}

impl From<Taken> for Earlier {
    fn from(taken: Taken) -> Self {
        Self {
            task: taken.task,
            now: taken.commit.clone(),
            had: taken.commit,
            closed: None,
        }
    }
}

impl Task {
    pub(crate) fn changed_earlier(&self) -> impl Iterator<Item = &Earlier> {
        self.earlier.iter().filter(|it| it.has_changed())
    }

    /// A conflict with only the base branch does not count, because an update brings nothing of
    /// that in.
    #[must_use]
    pub fn is_behind(&self) -> bool {
        self.changed_earlier().next().is_some() || self.conflicts_with_earlier()
    }

    pub(crate) fn conflicts_with_earlier(&self) -> bool {
        { self.update_conflict.as_ref() }.is_some_and(|conflict| !conflict.is_before_gates())
    }

    /// Nook found this conflict before the last gates.
    #[must_use]
    pub fn base_conflict(&self) -> Option<&UpdateConflict> {
        { self.update_conflict.as_deref() }.filter(|conflict| conflict.is_before_gates())
    }

    /// The conflict that the agent solves now, because Nook asked it to before the gates.
    #[must_use]
    pub fn solves_conflict_with(&self) -> Option<&UpdateConflict> {
        let states = (self.previous_state, self.state);
        let is_asked = states == (Some(TaskState::Verifying), TaskState::Running);
        self.base_conflict().filter(|_| is_asked)
    }

    /// An earlier task has changed since, or Nook could not update the task after the merge and
    /// does not try that again.
    #[must_use]
    pub fn needs_update(&self) -> bool {
        self.is_behind() || { self.push_failed.as_ref() }.is_some_and(PushFailed::is_about_earlier)
    }

    /// After a squash only git can tell, so the merge of an earlier task is enough as long as there
    /// is no pull request, or if Nook could not bring it in. A conflict from before the gates comes
    /// first.
    #[must_use]
    pub fn may_need_update(&self) -> bool {
        let is_merged = self.earlier.iter().any(Earlier::is_merged);
        let is_left = self.pull_request.is_none() || self.needs_update();
        let has_news = self.is_behind() || is_merged && is_left;
        has_news && self.base_conflict().is_none()
    }

    /// A pull request that is open already does not wait for a merge.
    #[must_use]
    pub fn too_early(&self) -> Option<String> {
        if let Some(changed) = self.changed_earlier().next() {
            return Some(changed.change());
        }
        if let Some(conflict) = &self.update_conflict {
            return Some(conflict.describe());
        }
        let status = self.pull_request_status.as_ref();
        let is_open = status.map_or(self.pull_request.is_some(), |status| {
            status.state == PullRequestState::Open
        });
        if is_open {
            return None;
        }
        // One without a commit has nothing that could be merged.
        let waits_for: Vec<_> = { self.earlier.iter() }
            .filter(|earlier| !earlier.is_merged() && earlier.now.is_some())
            .map(|earlier| match earlier.closed {
                Some(state) => format!(
                    "{} ({})",
                    say!("task {id}", id = earlier.task),
                    state.words()
                ),
                None => say!("task {id}", id = earlier.task),
            })
            .collect();
        (!waits_for.is_empty())
            .then(|| say!("it waits for the merge of {tasks}", tasks = and(waits_for)))
    }

    /// This is `None` if the reason of the state says it already, because the last run found it.
    #[must_use]
    pub fn about_earlier(&self) -> Option<String> {
        let is_open = self.state.is_finished() && !self.state.is_closed();
        let matters = self.is_behind() || self.base_conflict().is_some() || lacks_commit(self);
        if !is_open || !matters {
            return None;
        }
        // The reason is from the daemon, so it is in English.
        let in_reason = with_language(Language::English, || self.too_early())?;
        { self.too_early() }.filter(|_| !self.reason.contains(&in_reason))
    }

    #[must_use]
    pub fn built_on(&self, start: &str) -> BuiltOn {
        let of = { self.earlier.iter() }.map(|earlier| Taken {
            task: earlier.task,
            commit: earlier.had.clone(),
        });
        BuiltOn {
            start: start.to_owned(),
            of: of.collect(),
            from_github: None,
        }
    }

    /// A conflict from before the gates stays: the agent may be solving it, and the branch may have
    /// it unsolved.
    fn leave_old_conflict(&mut self) {
        let earlier = &self.earlier;
        let is_now =
            |of: &Taken| { earlier.iter() }.any(|it| (it.task, &it.now) == (of.task, &of.commit));
        self.update_conflict.take_if(|conflict| {
            !conflict.is_before_gates() && !conflict.built_on.of.iter().all(is_now)
        });
    }
}

/// With these, [`look`] does not go through all tasks for each event. They belong to one map of
/// tasks and have to be [told](Self::note) of each that changes.
#[derive(Debug, Clone, Default)]
pub struct Links {
    later: BTreeMap<TaskId, BTreeSet<TaskId>>,
    changed: BTreeSet<TaskId>,
}

impl Links {
    /// Nobody knows whether `tasks` changed since the last look.
    #[must_use]
    pub fn of(tasks: &BTreeMap<TaskId, Task>) -> Self {
        let mut links = Self::default();
        // A look at any other task changes nothing.
        let is_linked = |task: &&Task| !task.earlier.is_empty() || task.update_conflict.is_some();
        for task in tasks.values().filter(is_linked) {
            links.note(task);
        }
        links
    }

    pub(crate) fn note(&mut self, task: &Task) {
        self.changed.insert(task.id);
        for earlier in &task.earlier {
            self.later.entry(earlier.task).or_default().insert(task.id);
        }
    }
}

/// Only for those of `tasks` that have changed since the last look or have the changes of one that
/// did.
pub fn look(tasks: &mut BTreeMap<TaskId, Task>, links: &mut Links) {
    for id in mem::take(&mut links.changed) {
        let later = links.later.get(&id).into_iter().flatten();
        for &id in iter::once(&id).chain(later) {
            look_at(tasks, id);
        }
    }
}

fn look_at(tasks: &mut BTreeMap<TaskId, Task>, id: TaskId) {
    let Some(task) = tasks.get(&id) else {
        return;
    };
    let now = |earlier: &Earlier| {
        let now = tasks.get(&earlier.task)?;
        Some((now.commit.clone(), closed(now)))
    };
    let now: Vec<_> = task.earlier.iter().map(now).collect();
    let Some(task) = tasks.get_mut(&id) else {
        return;
    };
    for (earlier, now) in task.earlier.iter_mut().zip(now) {
        if let Some(now) = now {
            (earlier.now, earlier.closed) = now;
        }
    }
    task.leave_old_conflict();
}

fn closed(task: &Task) -> Option<TaskState> {
    let status = task.pull_request_status.as_ref();
    let is_known = status.is_some_and(|status| status.state == PullRequestState::Merged);
    Some(task.state).filter(|state| match state {
        TaskState::Merged => is_known,
        state => state.is_closed(),
    })
}

#[cfg(test)]
mod tests;
