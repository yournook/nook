//! Which tasks have to be kept in step with the earlier ones whose changes they started from.

use std::collections::{BTreeMap, BTreeSet};
use std::{iter, mem};

use serde::{Deserialize, Serialize};

use crate::pull_request::{PullRequestState, lacks_commit};
use crate::task::{Task, TaskId, TaskState};

use event::{BuiltOn, Taken, UpdateConflict};

pub mod event;

/// An earlier task whose changes the branch of a task has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Earlier {
    pub task: TaskId,
    /// Its commit that the branch has. Once a person approves the task, it is the one that
    /// the earlier task had then, because they decided that the task is right with it.
    pub had: Option<String>,
    /// Its commit now, or `None` if it has changed nothing.
    pub now: Option<String>,
    /// The state that it was closed in, if it was. It is Merged only once GitHub has named the
    /// commit of the base branch that has the changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<TaskState>,
}

impl Earlier {
    /// Whether its pull request was merged.
    #[must_use]
    pub fn is_merged(&self) -> bool {
        self.closed == Some(TaskState::Merged)
    }

    /// Whether it has another commit than the one that is known.
    #[must_use]
    pub fn has_changed(&self) -> bool {
        self.now != self.had
    }

    /// Says how it changed, and names both commits.
    #[must_use]
    pub fn change(&self) -> String {
        let short = |commit: &Option<String>| match commit {
            Some(commit) => format!("commit {}", commit.get(..8).unwrap_or(commit)),
            None => "no changes".to_owned(),
        };
        format!(
            "task {} has {} now, and this one has its {}",
            self.task,
            short(&self.now),
            short(&self.had)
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
    /// The earlier tasks that have another commit than the one that this task has.
    pub(crate) fn changed_earlier(&self) -> impl Iterator<Item = &Earlier> {
        self.earlier.iter().filter(|it| it.has_changed())
    }

    /// Whether an earlier task has changed since, so that a person has to look at the task. Not if
    /// only the base branch conflicts, because an update brings nothing of that in.
    #[must_use]
    pub fn is_behind(&self) -> bool {
        self.changed_earlier().next().is_some() || self.conflicts_with_earlier()
    }

    /// Whether an update with the newer changes of the earlier tasks conflicted.
    pub(crate) fn conflicts_with_earlier(&self) -> bool {
        { self.update_conflict.as_ref() }.is_some_and(|conflict| !conflict.is_before_gates())
    }

    /// The conflict with the base branch that Nook found before the last gates, if there was one.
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

    /// Whether the user has to bring new changes of an earlier task in: it has changed since, or
    /// Nook could not update the task after the merge and does not try that again.
    #[must_use]
    pub fn needs_update(&self) -> bool {
        self.is_behind() || { self.push_failed.as_ref() }.is_some_and(|failed| failed.in_update)
    }

    /// Whether an update can bring something in. After a squash only git can tell, so the
    /// merge of an earlier task is enough as long as there is no pull request, or if Nook could not
    /// bring it in. A conflict from before the gates comes first.
    #[must_use]
    pub fn may_need_update(&self) -> bool {
        let is_merged = self.earlier.iter().any(Earlier::is_merged);
        let is_left = self.pull_request.is_none() || self.needs_update();
        let has_news = self.is_behind() || is_merged && is_left;
        has_news && self.base_conflict().is_none()
    }

    /// Why it is too early for a pull request of the task, if it is. One that is open
    /// already does not wait for a merge.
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
                Some(state) => format!("task {} ({state})", earlier.task),
                None => format!("task {}", earlier.task),
            })
            .collect();
        (!waits_for.is_empty())
            .then(|| format!("it waits for the merge of {}", waits_for.join(" and ")))
    }

    /// What the user has to know about the earlier tasks, if the task has ended but is not
    /// closed: that one has changed since, or that the pull request waits for them. Also that the
    /// base branch conflicts. `None` if the reason of the state says it already, because the last run
    /// found it.
    #[must_use]
    pub fn about_earlier(&self) -> Option<String> {
        let is_open = self.state.is_finished() && !self.state.is_closed();
        let matters = self.is_behind() || self.base_conflict().is_some() || lacks_commit(self);
        { self.too_early() }
            .filter(|_| is_open && matters)
            .filter(|about| !self.reason.contains(about))
    }

    /// What is recorded about the changes of the earlier tasks that the branch has since `start`.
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

    /// Forgets a conflict with another commit of an earlier task than it has now. One from before the
    /// gates stays: the agent may be solving it, and the branch may have it unsolved.
    fn leave_old_conflict(&mut self) {
        let earlier = &self.earlier;
        let is_now =
            |of: &Taken| { earlier.iter() }.any(|it| (it.task, &it.now) == (of.task, &of.commit));
        self.update_conflict.take_if(|conflict| {
            !conflict.is_before_gates() && !conflict.built_on.of.iter().all(is_now)
        });
    }
}

/// Which tasks [`look`] has to look at after an event, so that it does not go through all of them for
/// each one. It belongs to one map of tasks and has to be [told](Self::note) of each that changes.
#[derive(Debug, Clone, Default)]
pub struct Links {
    /// The tasks that started from each one. Some may have been built on others since.
    later: BTreeMap<TaskId, BTreeSet<TaskId>>,
    /// The tasks that have changed since the last look.
    changed: BTreeSet<TaskId>,
}

impl Links {
    /// Those of `tasks`, about which nobody knows whether they changed since the last look.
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

    /// Takes in that `task` is new or has changed.
    pub(crate) fn note(&mut self, task: &Task) {
        self.changed.insert(task.id);
        for earlier in &task.earlier {
            self.later.entry(earlier.task).or_default().insert(task.id);
        }
    }
}

/// Finds out what the earlier tasks are now, for each of `tasks` that has changed since the last
/// look or has the changes of one that did. For any other task, that is what it was.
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

/// The state that `task` was closed in, see [`Earlier::closed`].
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
