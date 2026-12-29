//! Keeping a task in step with the earlier ones whose changes it started from.
//!
//! An earlier task can get another commit after the later one has started. The later one
//! goes on, and [`Earlier`] tells what its branch has and what the earlier task has now.
//! Like what holds a task back, that is not recorded: it comes from the other tasks.
//!
//! An [`Update`] moves the branch to the newer changes, as if it had started from them. The
//! new start is found as for a task that starts now, see [`crate::start`]. If it was not made
//! on top of the old one, for example after a squash, Nook makes a commit with the files of
//! the new start and both as its parents. So git takes the old start as what a merge of it
//! and the branch have in common, and what was only in the old start goes away. The same
//! commit is what an agent merges if there is a conflict.
//!
//! The pull request of the later task waits for the merge of the earlier ones, because until
//! then it would show their changes too, see [`Task::too_early`].

pub(crate) mod event;
pub(crate) mod taken;

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::bases::is_ancestor;
use crate::git::git;
use crate::github::lines;
use crate::pull_request::{BaseBranch, PullRequestState, Push, fetch, lacks_commit};
use crate::recheck;
use crate::start::{commit_tree, merge, needed_by};
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use event::{BuiltOn, Taken, Update, UpdateConflict};
use taken::keeps_changes_of;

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
    pub(crate) fn is_merged(&self) -> bool {
        self.closed == Some(TaskState::Merged)
    }

    /// Whether it has another commit than the one that is known.
    #[must_use]
    pub(crate) fn has_changed(&self) -> bool {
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
    /// The earlier tasks that have another commit than the one that this task has. Not one that is
    /// being taken in: the conflict with that says more.
    pub(crate) fn changed_earlier(&self) -> impl Iterator<Item = &Earlier> {
        let conflict = self.update_conflict.as_ref();
        let open = conflict.and_then(|conflict| conflict.taken_in);
        let earlier = self.earlier.iter();
        earlier.filter(move |it| it.has_changed() && Some(it.task) != open)
    }

    /// Whether an earlier task has changed since, so that a person has to look at the task. Not if
    /// only something that Nook found before the gates conflicts, because an update brings nothing of
    /// that in.
    #[must_use]
    pub fn is_behind(&self) -> bool {
        self.changed_earlier().next().is_some() || self.conflicts_with_earlier()
    }

    /// Whether an update with the newer changes of the earlier tasks conflicted.
    pub(crate) fn conflicts_with_earlier(&self) -> bool {
        { self.update_conflict.as_ref() }.is_some_and(|conflict| !conflict.is_before_gates())
    }

    /// The conflict that Nook found before the last gates, if there was one: with the base branch, or
    /// with another task that this one [takes in](crate::taken_in).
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
            .map(
                |earlier| match (earlier.closed, self.turned(earlier.task)) {
                    (Some(state), _) => format!("task {} ({state})", earlier.task),
                    (None, Some(turned)) => format!("task {} ({turned})", earlier.task),
                    (None, None) => format!("task {}", earlier.task),
                },
            )
            .collect();
        (!waits_for.is_empty())
            .then(|| format!("it waits for the merge of {}", waits_for.join(" and ")))
    }

    /// What the user has to know about the earlier tasks, if the task has ended but is not
    /// closed: that one has changed since, or that the pull request waits for them. Also that the
    /// base branch conflicts, or a task that this one has taken in. `None` if the reason of the state
    /// says it already, because the last run found it.
    #[must_use]
    pub fn about_earlier(&self) -> Option<String> {
        let is_open = self.state.is_finished() && !self.state.is_closed();
        let has_turned = self.taken_in.iter().any(|it| it.turned.is_some());
        let matters =
            self.is_behind() || self.base_conflict().is_some() || lacks_commit(self) || has_turned;
        { self.too_early() }
            .filter(|_| is_open && matters)
            .filter(|about| !self.reason.contains(about))
    }

    /// What is recorded about the changes of the earlier tasks that the branch has since `start`. If a
    /// person approved the task without those of one that was to be taken in, it does not have them.
    pub(crate) fn built_on(&self, start: &str) -> BuiltOn {
        let of = { self.earlier.iter() }.map(|earlier| Taken {
            task: earlier.task,
            commit: { earlier.had.clone() }.filter(|_| !self.lacks_changes_of(earlier.task)),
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

/// Finds out for each of `tasks` what the earlier ones that it has the changes of are now.
pub(crate) fn look(tasks: &mut BTreeMap<TaskId, Task>) {
    // Only those that another one started from, because this runs for almost every event.
    let now: BTreeMap<_, _> = { tasks.values() }
        .flat_map(|task| &task.earlier)
        .filter_map(|earlier| tasks.get(&earlier.task))
        .map(|task| (task.id, (task.commit.clone(), closed(task))))
        .collect();
    for task in tasks.values_mut() {
        for earlier in &mut task.earlier {
            if let Some((commit, closed)) = now.get(&earlier.task) {
                earlier.now.clone_from(commit);
                earlier.closed = *closed;
            }
        }
        task.leave_old_conflict();
    }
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

/// What a merge of newer changes into the commit of a task gives.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Merged {
    /// The commit has all of them, and that is recorded.
    Nothing,
    /// The merge is the commit itself if it has all of them, but another start is recorded.
    To(Update),
    Conflict(UpdateConflict),
}

/// Merges the changes in `built_on`, where the task `id` would start now, into its `commit`,
/// which is recorded to be built on `recorded`. No branch moves. If Nook does that by itself, they
/// are those of the branch `base`.
///
/// # Errors
///
/// Fails if git fails.
pub(crate) fn update(
    repo: &Path,
    id: TaskId,
    base: Option<BaseBranch>,
    mut built_on: BuiltOn,
    commit: &str,
    recorded: &BuiltOn,
) -> Result<Merged, Error> {
    let old = recorded.start.as_str();
    let tree = |commit: &str| {
        let tree = format!("{commit}^{{tree}}");
        let tree = git(repo, ["rev-parse", "--verify", &tree]).text()?;
        Ok::<_, Error>(tree.trim().to_owned())
    };
    let new = built_on.start.clone();
    let is_on_top = is_ancestor(repo, old, &new)?;
    let new_tree = tree(&new)?;
    if is_ancestor(repo, &new, commit)? && (is_on_top || new_tree == tree(old)?) {
        if built_on.of == recorded.of {
            return Ok(Merged::Nothing);
        }
        // The agent merged them before the earlier task had them as its commit.
        if !is_on_top {
            old.clone_into(&mut built_on.start);
        }
        ensure_kept(repo, id, &built_on, recorded)?;
        return Ok(Merged::To(Update {
            commit: commit.to_owned(),
            merged: commit.to_owned(),
            built_on,
            base,
        }));
    }
    let message = match &base {
        Some(base) => format!("Merge {base} for task {id}"),
        None => needed_by(id),
    };
    if !is_on_top {
        built_on.start = commit_tree(repo, &message, &new_tree, [&new, old])?;
    }
    let merged = merge(repo, &built_on.start, commit, &built_on.start)?;
    if !merged.files.is_empty() {
        return Ok(Merged::Conflict(UpdateConflict {
            commit: commit.to_owned(),
            built_on,
            files: lines(&merged.files),
            base,
            taken_in: None,
            left_in: None,
            not_asked: None,
        }));
    }
    let parents = [commit, built_on.start.as_str()];
    Ok(Merged::To(Update {
        commit: commit.to_owned(),
        merged: commit_tree(repo, &message, &merged.tree, parents)?,
        built_on,
        base,
    }))
}

/// Fails if the start of `built_on` has a commit of an earlier task that is not `recorded` for the
/// task `id`, but not its changes. Git merges no commit a second time, so an update cannot bring
/// them back.
fn ensure_kept(
    repo: &Path,
    id: TaskId,
    built_on: &BuiltOn,
    recorded: &BuiltOn,
) -> Result<(), Error> {
    for taken in &built_on.of {
        let before = { recorded.of.iter() }.find(|it| it.task == taken.task);
        let before = before.and_then(|before| before.commit.as_deref());
        let Some(commit) = { taken.commit.as_deref() }.filter(|now| Some(*now) != before) else {
            continue;
        };
        // After a squash, the start has the changes and not the commit.
        if is_ancestor(repo, commit, &built_on.start)?
            && !keeps_changes_of(repo, &built_on.start, commit, before)?
        {
            let earlier = taken.task;
            return Err(Error::other(format!(
                "task {id} has the last commit of task {earlier}, but an update took its changes \
                 away before, and Git does not merge them again; commit them anew in task {earlier}"
            )));
        }
    }
    Ok(())
}

impl Push<'_> {
    /// Whether the pull request would show changes of an earlier task that was merged as its
    /// own: the base branch on GitHub has them, but not the commit on which the branch is
    /// built. That is so after a squash and a rebase.
    pub(crate) fn shows_others(&self, store: &EventStore) -> Result<bool, Error> {
        let task = store.task(self.id)?;
        for earlier in task.earlier.iter().filter(|earlier| earlier.is_merged()) {
            let status = store.task(earlier.task)?.pull_request_status;
            let status = status.filter(|status| status.base.as_git() == self.base);
            let Some(named) = status.and_then(|status| status.base_commit) else {
                continue;
            };
            fetch(self.repo, self.environment, &named)?;
            let history = store.history(self.id)?;
            let (commit, changes) = recheck::verified(self.id, &history)?;
            let has_only_its_own = is_ancestor(self.repo, &named, commit)?
                || is_ancestor(self.repo, &changes.base_commit, &named)?;
            if !has_only_its_own {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests;
