//! Keeping a task in step with the earlier ones whose changes it started from.
//!
//! An earlier task can get another commit after the later one has started. The later one
//! goes on, and [`Earlier`] tells what its branch has and what the earlier task has now.
//! Like what holds a task back, that is not recorded: it comes from the other tasks.
//!
//! An [`Update`] moves the branch to the newer changes, as if it had started from them. The
//! new start is found as for a task that starts now, see [`crate::run::start`]. If it was not made
//! on top of the old one, for example after a squash, Nook makes a commit with the files of
//! the new start and both as its parents. So git takes the old start as what a merge of it
//! and the branch have in common, and what was only in the old start goes away. The same
//! commit is what an agent merges if there is a conflict.
//!
//! The pull request of the later task waits for the merge of the earlier ones, because until
//! then it would show their changes too, see
//! [`Task::too_early`](crate::records::task::Task::too_early).

use std::path::Path;

use crate::Error;
use crate::records::pull_request::{BaseBranch, Push, fetch};
use crate::records::store::EventStore;
use crate::records::task::TaskId;
use crate::repository::bases::is_ancestor;
use crate::repository::git::{git, merge};
use crate::repository::github::lines;
use crate::run::recheck;
use crate::run::start::{commit_tree, needed_by};

pub use nook_protocol::earlier::*;

use event::{BuiltOn, Update, UpdateConflict};
use taken::keeps_changes_of;

pub(crate) mod taken;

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
