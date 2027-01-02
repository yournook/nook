//! Keeping a task in step with the earlier ones whose changes it started from.
//!
//! If the new start was not made on top of the old one, for example after a squash, nook makes a
//! commit with the files of the new start and both as its parents. So git takes the old start as
//! what a merge of it and the branch have in common, and what was only in the old start goes away.
//! The same commit is what an agent merges if there is a conflict.

use std::path::Path;

use crate::Error;
use crate::records::pull_request::{BaseBranch, Push, fetch};
use crate::records::store::EventStore;
use crate::records::task::TaskId;
use crate::repository::bases::{has_changes_of, is_ancestor};
use crate::repository::git::{git, merge};
use crate::repository::github::lines;
use crate::run::recheck;
use crate::run::start::{commit_tree, needed_by};

pub use nook_protocol::earlier::*;

use event::{BuiltOn, Update, UpdateConflict};
use taken::keeps_changes_of;

pub(crate) mod taken;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Merged {
    Nothing,
    /// The merge can be the commit itself, with another start to record.
    To(Update),
    Conflict(UpdateConflict),
}

/// No branch moves. If nook updates by itself, the changes are those of the branch `base`.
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
        // The agent merged the changes already.
        if !is_on_top {
            old.clone_into(&mut built_on.start);
        }
        ensure_kept(repo, id, &built_on, recorded)?;
        return Ok(Merged::To(Update {
            commit: commit.to_owned(),
            merged: commit.to_owned(),
            built_on,
            base,
            for_pull_request: false,
            by_person: false,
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
        for_pull_request: false,
        by_person: false,
    }))
}

/// Merges the commit `newest` of the branch `base` into `commit` of the task. No branch moves. `None`
/// if the merge would take something away.
pub(crate) fn update_to(
    (repo, id, base): (&Path, TaskId, &str),
    newest: String,
    commit: &str,
    recorded: &BuiltOn,
) -> Result<Option<Merged>, Error> {
    let start = &*recorded.start;
    if is_ancestor(repo, &newest, commit)? {
        return Ok(Some(Merged::Nothing));
    }
    // Otherwise the merge would take away what else the start has, such as changes of an earlier
    // task or commits that nobody has pushed.
    let has_start = is_ancestor(repo, start, &newest)?
        || has_changes_of(|| git(repo, [""; 0]), &newest, start)?;
    if !has_start {
        return Ok(None);
    }
    let built_on = BuiltOn {
        start: newest.clone(),
        of: recorded.of.clone(),
        from_github: Some(newest),
    };
    update(repo, id, Some(base.into()), built_on, commit, recorded).map(Some)
}

/// Git merges no commit a second time, so an update cannot bring back the changes of one that the
/// start has without them.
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
