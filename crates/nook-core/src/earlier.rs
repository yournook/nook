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

pub(crate) mod event;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::bases::{Bases, heads, is_ancestor};
use crate::git::git;
use crate::pull_request::{PullRequestState, fetch, lacks_commit};
use crate::start::{Start, Starts, merge};
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId, TaskState};
use crate::task_git::TaskGit;
use event::{BuiltOn, Taken, Update};

/// An earlier task whose changes the branch of a task has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Earlier {
    pub task: TaskId,
    /// Its commit that the branch has. Once a person approves the task, it is the one that
    /// the earlier task had then, because they decided that the task is right with it.
    pub had: Option<String>,
    /// Its commit now, or `None` if it has changed nothing.
    pub now: Option<String>,
    /// Whether GitHub said that its pull request was merged.
    pub is_merged: bool,
}

impl Earlier {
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
            is_merged: false,
        }
    }
}

impl Task {
    /// The earlier tasks that have another commit than the one that this task has.
    pub fn changed_earlier(&self) -> impl Iterator<Item = &Earlier> {
        self.earlier.iter().filter(|earlier| earlier.has_changed())
    }

    /// The conflict that keeps newer changes of the earlier tasks out of the branch.
    #[must_use]
    pub fn update_conflict(&self) -> Option<&Update> {
        { self.update.as_deref() }.filter(|update| update.conflicts())
    }

    /// Whether an earlier task has changed since, so that a person has to look at the task.
    #[must_use]
    pub fn is_behind(&self) -> bool {
        self.changed_earlier().next().is_some() || self.update_conflict().is_some()
    }

    /// Whether an update can bring something in. After a squash only git can tell, so the
    /// merge of an earlier task is enough as long as there is no pull request.
    #[must_use]
    pub fn may_need_update(&self) -> bool {
        let is_merged = self.earlier.iter().any(|earlier| earlier.is_merged);
        self.is_behind() || is_merged && self.pull_request.is_none()
    }

    /// Why it is too early for a pull request of the task, if it is. One that is open
    /// already does not wait for a merge.
    #[must_use]
    pub fn too_early(&self) -> Option<String> {
        if let Some(changed) = self.changed_earlier().next() {
            return Some(changed.change());
        }
        if let Some(update) = self.update_conflict() {
            let files = update.files.join(", ");
            return Some(format!(
                "the newer changes that it needs conflict in {files}"
            ));
        }
        let is_open = { self.pull_request_status.as_ref() }
            .map_or(self.pull_request.is_some(), |status| {
                status.state == PullRequestState::Open
            });
        let open = { self.earlier.iter() }.filter(|earlier| !earlier.is_merged && !is_open);
        // The changes of one without a commit are none, so nothing of it is ever merged.
        let open: Vec<_> = open
            .filter(|earlier| earlier.now.is_some())
            .map(|earlier| format!("task {}", earlier.task))
            .collect();
        (!open.is_empty()).then(|| format!("it waits for the merge of {}", open.join(" and ")))
    }

    /// What the user has to know about the earlier tasks, if the task has ended: that one has
    /// changed since, or that the pull request waits for them.
    #[must_use]
    pub fn about_earlier(&self) -> Option<String> {
        let is_open = self.state.is_finished() && !self.state.is_closed();
        // The reason of the state already has what the last run found.
        { self.too_early() }
            .filter(|_| is_open && (self.is_behind() || lacks_commit(self)))
            .filter(|about| !self.reason.contains(about))
    }

    /// Forgets an update that was made from another commit of an earlier task.
    fn leave_old_update(&mut self) {
        let now = |of: &Taken| {
            let mut earlier = self.earlier.iter();
            earlier.any(|earlier| earlier.task == of.task && earlier.now == of.commit)
        };
        if let Some(update) = &self.update
            && !update.built_on.of.iter().all(now)
        {
            self.update = None;
        }
    }
}

/// Finds out for each of `tasks` what the earlier ones that it has the changes of are now.
pub(crate) fn look(tasks: &mut BTreeMap<TaskId, Task>) {
    let now: BTreeMap<_, _> = { tasks.values() }
        .map(|task| (task.id, (task.commit.clone(), was_merged(task))))
        .collect();
    for task in tasks.values_mut().filter(|task| !task.earlier.is_empty()) {
        for earlier in &mut task.earlier {
            if let Some((commit, is_merged)) = now.get(&earlier.task) {
                earlier.now.clone_from(commit);
                earlier.is_merged = *is_merged;
            }
        }
        task.leave_old_update();
    }
}

/// Whether GitHub said that the pull request of `task` was merged. The state alone changes a
/// moment earlier, when the commit that has the changes is not known yet.
fn was_merged(task: &Task) -> bool {
    let status = task.pull_request_status.as_ref();
    task.state == TaskState::Merged
        && status.is_some_and(|status| status.state == PullRequestState::Merged)
}

/// What the branch of `task` is built on by now, if it has got newer changes of the earlier
/// tasks since `start`. That is so after an update, and if an agent merged them, also if that
/// merge is not committed yet.
pub(crate) fn taken_since(
    git: &TaskGit,
    task: &Task,
    history: &History,
    start: &str,
) -> Result<Option<BuiltOn>, Error> {
    let heads = heads(git)?;
    let has = |commit: &str| {
        for head in &heads {
            let is_in = ["merge-base", "--is-ancestor", commit, head];
            if git.git(is_in).succeeds()? {
                return Ok::<_, Error>(true);
            }
        }
        Ok(false)
    };
    if let Some(update) = &history.update
        && has(&update.built_on.start)?
    {
        return Ok(Some(update.built_on.clone()));
    }
    let mut starts = Bases::default();
    let mut of = Vec::new();
    for earlier in &task.earlier {
        let mut commit = earlier.had.clone();
        if let Some(now) = earlier.now.as_ref().filter(|_| earlier.has_changed())
            && has(now)?
        {
            commit = Some(now.clone());
            starts.add(commit.clone());
        }
        let task = earlier.task;
        of.push(Taken { task, commit });
    }
    if starts == Bases::default() {
        return Ok(None);
    }
    Ok(Some(BuiltOn {
        start: starts.merged(git, start)?,
        of,
        from_github: None,
    }))
}

impl Starts<'_> {
    /// Merges what the earlier tasks changed since into `commit` of `task`, whose changes are
    /// compared with `old`. No branch moves. Returns `None` if the commit has all of it.
    ///
    /// # Errors
    ///
    /// Fails if the changes of the earlier tasks conflict with each other, and as
    /// [`Starts::find`] does.
    pub(crate) fn update(
        &self,
        store: &EventStore,
        task: &Task,
        commit: &str,
        old: &str,
    ) -> Result<Option<Update>, Error> {
        let mut built_on = match self.find(store, task)? {
            Start::At(built_on) => built_on,
            Start::Conflict(conflict) => {
                return Err(Error::other(format!("{conflict}; correct one of them")));
            }
        };
        let tree = |commit: &str| {
            let tree = format!("{commit}^{{tree}}");
            let tree = git(self.repo, ["rev-parse", "--verify", &tree]).text()?;
            Ok::<_, Error>(tree.trim().to_owned())
        };
        let new = built_on.start.clone();
        let is_on_top = is_ancestor(self.repo, old, &new)?;
        let new_tree = tree(&new)?;
        if is_ancestor(self.repo, &new, commit)? && (is_on_top || new_tree == tree(old)?) {
            return Ok(None);
        }
        if !is_on_top {
            built_on.start = self.commit_tree(task.id, &new_tree, [&new, old])?;
        }
        let merged = merge(self.repo, commit, &built_on.start)?;
        let is_clean = merged.files.is_empty();
        let made = is_clean.then(|| {
            let parents = [commit, built_on.start.as_str()];
            self.commit_tree(task.id, &merged.tree, parents)
        });
        Ok(Some(Update {
            commit: commit.to_owned(),
            merged: made.transpose()?,
            built_on,
            files: merged.files,
        }))
    }

    /// Whether a pull request of `commit` would show changes of a merged earlier task: the
    /// base branch on GitHub has them, but not `old`, on which the branch is built. That is
    /// so after a squash and a rebase.
    pub(crate) fn shows_others(
        &self,
        store: &EventStore,
        task: &Task,
        commit: &str,
        old: &str,
    ) -> Result<bool, Error> {
        for earlier in task.earlier.iter().filter(|earlier| earlier.is_merged) {
            let status = store.task(earlier.task)?.pull_request_status;
            let status = status.filter(|status| status.base == self.base);
            let Some(named) = status.and_then(|status| status.base_commit) else {
                continue;
            };
            fetch(self.repo, self.environment, &named)?;
            if !is_ancestor(self.repo, &named, commit)? && !is_ancestor(self.repo, old, &named)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
