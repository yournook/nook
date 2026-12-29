//! Taking in another task whose pull request GitHub is about to merge by itself.
//!
//! If the changes of a task conflict with such a pull request, the conflict is certain to come. So the
//! task gets the commit of the other one before its gates, and [comes after](crate::dependency) it from
//! then on. Everything that holds for a task that a person let come after another one holds here too:
//! [`crate::earlier`] says what its own changes are and when its pull request is opened.
//!
//! This decides which tasks that is about, and what is said if the other one changes its mind. What
//! was taken in stays in the branch then. The [run](crate::task_run) of the task does the rest.

pub(crate) mod event;

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::conflicts::{Comes, ConflictWith, MAX_FILES, OtherTask, is_after};
use crate::earlier::Earlier;
use crate::earlier::event::BuiltOn;
use crate::pull_request::{PullRequestState, PullRequestStatus};
use crate::task::{Task, TaskId, TaskState};
use event::TaskTakenIn;

/// Another task that a task has taken in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakenTask {
    #[serde(flatten)]
    pub taken: TaskTakenIn,
    /// Why its pull request is not merged by itself as it was, if that is so. No event says it: it
    /// comes from the other task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turned: Option<Turned>,
    /// Whether the branch lacks its changes, because a person approved the task without them. The
    /// conflict comes back once the other task is merged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_missing: bool,
}

/// How a task that was taken in has changed its mind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Turned {
    Dropped,
    Cleaned,
    /// Its pull request was closed without a merge.
    Closed,
    /// It has other commits than those that were taken in.
    NewCommits,
    /// GitHub does not merge its pull request by itself anymore.
    AutoMergeOff,
}

/// What is said in brackets after the number of the task.
impl fmt::Display for Turned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Dropped => "dropped",
            Self::Cleaned => "cleaned",
            Self::Closed => "its pull request was closed without a merge",
            Self::NewCommits => "its pull request has other commits",
            Self::AutoMergeOff => "its pull request does not merge by itself anymore",
        })
    }
}

/// A task whose pull request GitHub is about to merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Merging {
    pub(crate) task: TaskId,
    pub(crate) pull_request: u64,
    /// What GitHub merges, which is what passed the gates of the task.
    pub(crate) commit: String,
}

impl PullRequestStatus {
    /// Whether it is open and GitHub merges it once its checks have passed. Not if nobody knows it.
    pub(crate) fn merges_by_itself(&self) -> bool {
        self.state == PullRequestState::Open && self.auto_merge == Some(true) && !self.is_draft
    }
}

impl Merging {
    /// What GitHub is about to merge of `task` into the branch `base`, if anything. Its pull request
    /// must have exactly the commit that passed: nobody has checked what somebody else pushed to it.
    pub(crate) fn of(task: &Task, base: &str) -> Option<Self> {
        let status = task.pull_request_status.as_ref()?;
        let open = task.pull_request.as_ref()?;
        let commit = task.commit.as_ref()?;
        let is_so = task.state == TaskState::Passed
            && status.merges_by_itself()
            && status.base.as_git() == base
            && task.pull_request_unreachable.is_none()
            && open.commit == *commit
            && status.commit == *commit;
        is_so.then(|| Self {
            task: task.id,
            pull_request: open.number,
            commit: commit.clone(),
        })
    }

    /// Those that the task `id` can take in, by their numbers. None that it comes after already,
    /// because it has the changes of that one. None that comes after it either, also if only the branch
    /// says that: the two would wait for the merge of each other.
    pub(crate) fn others(tasks: &BTreeMap<TaskId, Task>, id: TaskId, base: &str) -> Vec<Self> {
        let others = tasks.values();
        others
            .filter(|other| !is_after(tasks, id, other.id))
            .filter_map(|other| Self::of(other, base))
            .collect()
    }
}

impl Task {
    /// Whether the task may take another one in before its gates, as far as the task itself says that.
    /// One with an open pull request does not: whichever is merged later takes in the base branch. One
    /// that has a conflict already does not get a second one.
    pub(crate) fn may_take_in(&self) -> bool {
        let has_none = match (&self.pull_request, &self.pull_request_status) {
            (None, _) => true,
            (Some(_), Some(status)) => status.state == PullRequestState::Closed,
            // Nobody knows.
            (Some(_), None) => false,
        };
        has_none && self.update_conflict.is_none()
    }

    /// Takes in that the task comes after another one now. Its branch does not have the changes yet.
    pub(crate) fn note_taken_in(&mut self, taken: &TaskTakenIn) {
        self.after.push(taken.task);
        self.earlier.push(Earlier {
            task: taken.task,
            had: None,
            now: Some(taken.commit.clone()),
            closed: None,
        });
        self.earlier.sort_by_key(|earlier| earlier.task);
        self.taken_in.push(TakenTask {
            taken: taken.clone(),
            turned: None,
            is_missing: false,
        });
    }

    /// Forgets the conflict that is still open, because a person approved the task as it is. If that
    /// is with a task that is being taken in, the branch does not have the changes of that one.
    pub(crate) fn leave_conflict(&mut self) {
        let left = self.update_conflict.take();
        let left = left.filter(|conflict| !conflict.is_merged());
        let other = left.and_then(|conflict| conflict.taken_in);
        for it in &mut self.taken_in {
            it.is_missing |= Some(it.taken.task) == other;
        }
    }

    /// Notes which tasks that were taken in the branch has by now, as `built_on` says. That can also name
    /// one without a commit: something else was taken in, and the branch still lacks the changes.
    pub(crate) fn note_changes_of_taken(&mut self, built_on: &BuiltOn) {
        for it in &mut self.taken_in {
            let mut of = built_on.of.iter();
            it.is_missing &= !of.any(|of| of.task == it.taken.task && of.commit.is_some());
        }
    }

    /// Forgets the tasks that were taken in and that this one does not come after anymore. If the branch
    /// lacks the changes of such a task, there is nothing to solve and nothing to wait for either.
    pub(crate) fn forget_taken_in(&mut self) {
        let gone = |task: TaskId| !self.after.contains(&task);
        self.update_conflict
            .take_if(|conflict| !conflict.is_merged() && conflict.taken_in.is_some_and(gone));
        let merged = self.update_conflict.as_ref();
        let merged = merged.and_then(|conflict| conflict.taken_in);
        for it in self.taken_in.iter().filter(|it| gone(it.taken.task)) {
            let task = it.taken.task;
            self.earlier.retain(|earlier| {
                earlier.task != task || earlier.had.is_some() || merged == Some(task)
            });
        }
        self.taken_in.retain(|it| !gone(it.taken.task));
    }

    /// Whether a person approved the task as it is, without the changes of `other`, which it was to
    /// take in.
    pub(crate) fn lacks_changes_of(&self, other: TaskId) -> bool {
        let mut taken = self.taken_in.iter();
        taken.any(|it| it.taken.task == other && it.is_missing)
    }

    /// How the task `other` has changed its mind, if this one has taken it in and it did.
    pub(crate) fn turned(&self, other: TaskId) -> Option<Turned> {
        let mut taken = self.taken_in.iter();
        taken.find(|it| it.taken.task == other)?.turned
    }
}

/// How `other`, whose `commit` was taken in, has changed its mind. What nobody knows is not claimed.
fn turned(other: &Task, commit: &str) -> Option<Turned> {
    match other.state {
        TaskState::Dropped => return Some(Turned::Dropped),
        TaskState::Cleaned => return Some(Turned::Cleaned),
        TaskState::Merged => return None,
        _ => {}
    }
    let status = other.pull_request_status.as_ref()?;
    match status.state {
        PullRequestState::Merged => return None,
        PullRequestState::Closed => return Some(Turned::Closed),
        PullRequestState::Open => {}
    }
    // GitHub can still name the commit of before the last push of Nook.
    let pushed = other.pull_request.as_ref().map(|open| &open.commit);
    let is_by_others = Some(&status.commit) != pushed && status.commit != commit;
    if other.commit.as_deref() != Some(commit) || is_by_others {
        return Some(Turned::NewCommits);
    }
    (status.auto_merge == Some(false)).then_some(Turned::AutoMergeOff)
}

/// Finds out for each of `tasks` whether those that it has taken in have changed their mind.
pub(crate) fn look(tasks: &mut BTreeMap<TaskId, Task>) {
    let mut found = Vec::new();
    for task in tasks.values() {
        for (at, taken) in task.taken_in.iter().enumerate() {
            let taken = &taken.taken;
            // An update or an approval can have brought a newer commit.
            let had = task.earlier.iter().find(|it| it.task == taken.task);
            let had = had.and_then(|earlier| earlier.had.as_ref());
            let commit = had.unwrap_or(&taken.commit);
            let other = tasks.get(&taken.task);
            found.push((task.id, at, other.and_then(|other| turned(other, commit))));
        }
    }
    for (id, at, turned) in found {
        if let Some(task) = tasks.get_mut(&id) {
            task.taken_in[at].turned = turned;
        }
    }
}

/// What is shown of the tasks that `task` has taken in and that are not merged yet. `base` is the
/// base branch.
pub(crate) fn shown(
    task: &Task,
    tasks: &BTreeMap<TaskId, Task>,
    base: &str,
) -> impl Iterator<Item = ConflictWith> {
    task.taken_in.iter().filter_map(move |it| {
        let taken = &it.taken;
        let other = tasks.get(&taken.task)?;
        let status = other.pull_request_status.as_ref();
        let is_merged = status.is_some_and(|status| status.state == PullRequestState::Merged);
        if is_merged || other.state == TaskState::Merged {
            return None;
        }
        let open = task.base_conflict();
        let open = open.filter(|open| open.taken_in == Some(taken.task));
        let files = open.map_or(&taken.files, |open| &open.files);
        Some(ConflictWith {
            base: base.to_owned(),
            task: Some(OtherTask::of(other)),
            files: files.iter().take(MAX_FILES).cloned().collect(),
            more_files: files.len().saturating_sub(MAX_FILES),
            comes: match open {
                None if it.is_missing => Comes::AfterAMerge,
                None => Comes::TakenIn,
                Some(_) if task.solves_conflict_with().is_some() => Comes::BeingSolved,
                Some(_) if task.can_be_fixed() => Comes::Now,
                Some(_) => Comes::AfterAnotherRun,
            },
            turned: it.turned,
        })
    })
}

#[cfg(test)]
mod tests;
