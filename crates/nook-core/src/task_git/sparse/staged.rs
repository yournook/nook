//! What is staged for the files outside the patterns of a sparse checkout.
//!
//! Of such a file, often only the index of the worktree itself has a change: `git merge` stages
//! what others changed there, and writes nothing to the worktree. Nook makes a commit from the files
//! in the worktree, and replaces that index with its own. So it takes over what a merge staged that
//! it asked an agent for, and makes no commit if there is anything else.

use std::collections::HashSet;
use std::path::Path;

use super::{Outside, displayed};
use crate::Error;
use crate::event::Update;
use crate::start::merge_with;
use crate::task_git::{MAX_LISTED, TaskGit, read_if_exists, remove};

/// What Nook knows about how the index of a worktree came to differ from `HEAD`.
#[derive(Debug, Default)]
pub(crate) struct Expected {
    /// The commits that Nook asked an agent to merge, or may have.
    pub(crate) merges: Vec<String>,
    /// The last update with newer changes of earlier tasks. If the daemon ended right after the
    /// branch had it, the index is still from before.
    pub(crate) update: Option<Update>,
}

impl TaskGit {
    /// Fills the index with `HEAD` and with what a merge staged that is `expected`, for a commit
    /// after which the index replaces that of the worktree itself.
    ///
    /// # Errors
    ///
    /// Fails also if only the index of the worktree has a change of a file outside the patterns
    /// that is not `expected`, because the change would be lost.
    pub(crate) fn read_to_replace(&self, expected: &Expected) -> Result<(), Error> {
        self.read_with_merge(expected)?
            .map_or(Ok(()), |lost| Err(Error::other(lost)))
    }

    /// Like [`read_to_replace`](Self::read_to_replace), but returns what would be lost. The index
    /// then has only `HEAD`.
    pub(in crate::task_git) fn read_with_merge(
        &self,
        expected: &Expected,
    ) -> Result<Option<String>, Error> {
        self.git(["read-tree", "--reset", "HEAD"]).run()?;
        // Also a file that somebody staged as deleted.
        let in_head = self.mark_left_out(&self.index)?;
        let copy = self.index.with_extension("own");
        let lost = self
            .copy_marked(&copy)
            .and_then(|own| own.map_or(Ok(None), |own| self.take(&copy, in_head, own, expected)));
        remove(&copy)?;
        lost
    }

    /// Takes over what an `expected` merge staged in `copy`, that of the index of the worktree
    /// itself, or returns why something in there would be lost. `in_head` and `own` are the files
    /// outside that `HEAD` and `copy` have.
    fn take(
        &self,
        copy: &Path,
        in_head: Outside,
        own: Outside,
        expected: &Expected,
    ) -> Result<Option<String>, Error> {
        if let Some(path) = own.in_conflict.iter().min() {
            return Ok(Some(in_conflict(path)));
        }
        let merging = self.merging()?;
        let mut lost: HashSet<_> = if merging.is_some() {
            // A commit would end the merge, and Git stages a file outside for no commit.
            in_head.all.into_iter().chain(own.all).collect()
        } else {
            in_head.gone.into_iter().chain(own.gone).collect()
        };
        self.keep_differing(copy, "HEAD", &mut lost)?;
        if let Some(update) = &expected.update
            && self.head()? == update.merged
        {
            self.keep_differing(copy, &update.commit, &mut lost)?;
        }
        let staged = lost.clone();
        if let Some(commit) = expected.asked(merging.as_deref()) {
            self.keep_differing(copy, commit, &mut lost)?;
            let merged = merge_with(|| self.git([""; 0]), "HEAD", commit)?;
            // What Git writes for a file in conflict is no result of the merge.
            let files: HashSet<String> = merged.files.into_iter().collect();
            let mut unclear = lost.clone();
            self.keep_differing(copy, &merged.tree, &mut unclear)?;
            lost.retain(|path| {
                unclear.contains(path) || files.contains(&*String::from_utf8_lossy(path))
            });
        }
        if let Some(path) = lost.iter().min() {
            return self.only_staged(path).map(Some);
        }
        self.copy_entries(copy, staged)?;
        Ok(None)
    }

    /// Removes the files from `paths` that `index` has as `commit` does, which can also be a tree.
    fn keep_differing(
        &self,
        index: &Path,
        commit: &str,
        paths: &mut HashSet<Vec<u8>>,
    ) -> Result<(), Error> {
        let differs = [
            "diff-index",
            "--cached",
            "--name-only",
            "--no-renames",
            "-z",
        ];
        let differs = self.git_in(&self.worktree, index, differs);
        let differs = differs.args(["--ignore-submodules=dirty", commit, "--"]);
        let differs = differs.bytes()?;
        let differs: HashSet<&[u8]> = differs.split(|&byte| byte == 0).collect();
        paths.retain(|path| differs.contains(&**path));
        Ok(())
    }

    /// Changes `paths` in the index to what `from` has, also if that is nothing.
    fn copy_entries(&self, from: &Path, mut paths: HashSet<Vec<u8>>) -> Result<(), Error> {
        if paths.is_empty() {
            return Ok(());
        }
        let entries = self.git_in(&self.worktree, from, ["ls-files", "--stage", "-z"]);
        let entries = entries.bytes()?;
        let mut added = Vec::new();
        for entry in entries.split(|&byte| byte == 0) {
            let path = entry.splitn(2, |&byte| byte == b'\t').nth(1);
            if path.is_some_and(|path| paths.remove(path)) {
                added.extend([entry, b"\0"].concat());
            }
        }
        // The mode 0 deletes an entry. A file can be in the place of a deleted directory.
        let none = format!("0 {}\t", "0".repeat(self.head()?.len()));
        let deleted = paths
            .iter()
            .flat_map(|path| [none.as_bytes(), path, b"\0"].concat());
        let lines: Vec<u8> = deleted.chain(added).collect();
        self.feed(&self.index, &["update-index", "-z", "--index-info"], &lines)?;
        self.mark_left_out(&self.index).map(drop)
    }

    /// The content of `MERGE_HEAD`, which Git has until a merge is committed. It is one commit, or
    /// several on lines of their own.
    fn merging(&self) -> Result<Option<String>, Error> {
        let content = read_if_exists(&self.git_dir.join("MERGE_HEAD"))?;
        Ok(content.map(|it| String::from_utf8_lossy(&it).trim_end().to_owned()))
    }

    /// Whether there is a sparse checkout with an `expected` merge that is not committed. The files
    /// in the worktree can then be as before all the same.
    pub(crate) fn has_merge_to_commit(&self, expected: &Expected) -> Result<bool, Error> {
        Ok(self.has_patterns()? && expected.asked(self.merging()?.as_deref()).is_some())
    }

    /// Brings the index of the worktree itself to `HEAD` if a daemon ended after `update` had moved
    /// the branch and before that index did. What somebody staged since stays.
    ///
    /// # Errors
    ///
    /// Fails if git fails, also because somebody staged a change of a file that the update changed.
    /// The index is as before then.
    pub(crate) fn finish_move(&self, update: &Update) -> Result<(), Error> {
        if self.head()? != update.merged {
            return Ok(());
        }
        let copy = self.index.with_extension("own");
        let moved = self.copy_marked(&copy).and_then(|own| {
            if own.is_none() {
                return Ok(());
            }
            let merge = ["read-tree", "-m", "-i", &update.commit, &update.merged];
            self.git_in(&self.worktree, &copy, merge).run()?;
            self.mark_left_out(&copy)?;
            self.publish(&copy)
        });
        remove(&copy)?;
        moved
    }

    /// Why Nook has not committed one of `changes`, entries of `git status`, as the end of an error
    /// that lists them. Empty if none of the first ones is a tracked file outside the patterns.
    pub(crate) fn why_not_committed(&self, changes: &[String]) -> String {
        let why = self.find_not_committed(changes);
        why.ok()
            .flatten()
            .map_or_else(String::new, |why| format!("\n{why}"))
    }

    fn find_not_committed(&self, changes: &[String]) -> Result<Option<String>, Error> {
        if !self.has_patterns()? {
            return Ok(None);
        }
        self.git(["read-tree", "--reset", "HEAD"]).run()?;
        let in_head = self.mark_left_out(&self.index)?;
        let copy = self.index.with_extension("own");
        let own = self.copy_marked(&copy);
        remove(&copy)?;
        // Only the index of the worktree has a file that is staged as new.
        let own = own?.map_or_default(|own| own.all);
        let outside = in_head.all.iter().chain(&own);
        let outside: HashSet<_> = outside.map(|it| String::from_utf8_lossy(it)).collect();
        let changes = changes.iter().take(MAX_LISTED);
        let mut changes = changes.filter_map(|it| Some((it.get(..2)?, it.get(3..)?)));
        let Some((letters, path)) = changes.find(|(_, path)| outside.contains(*path)) else {
            return Ok(None);
        };
        let path = path.as_bytes();
        if letters.contains('U') || ["AA", "DD"].contains(&letters) {
            return Ok(Some(in_conflict(path)));
        }
        if letters.ends_with(' ') {
            return self.only_staged(path).map(Some);
        }
        Ok(Some(format!(
            "{} is outside the patterns of the sparse checkout, so Git leaves it out of a commit; \
             commit it yourself with git add --sparse and git commit, or delete it if you do not \
             need the change",
            displayed(path)
        )))
    }

    /// Why a change of the file at `path`, which only the index of the worktree has, stops Nook.
    /// `git add` would stage that the file is gone.
    fn only_staged(&self, path: &[u8]) -> Result<String, Error> {
        // After a reset, the files of others would count as changes of the task.
        let undo = match self.merging()? {
            Some(_) => "git merge --abort",
            None => "git reset",
        };
        Ok(format!(
            "a change of {} is staged but not committed, and the file is outside the patterns of \
             the sparse checkout, so the change would be lost; commit it yourself with git commit, \
             or give it up with {undo}",
            displayed(path)
        ))
    }
}

impl Expected {
    /// The commit that `merging`, the content of `MERGE_HEAD`, names, if Nook asked for that.
    fn asked<'a>(&self, merging: Option<&'a str>) -> Option<&'a str> {
        merging.filter(|merging| self.merges.iter().any(|asked| asked == merging))
    }
}

/// Why the file at `path`, which a merge left in conflict, stops Nook.
fn in_conflict(path: &[u8]) -> String {
    format!(
        "{} is in conflict and outside the patterns of the sparse checkout, so Nook cannot commit \
         it; write the file as it should be, and commit it yourself with git add --sparse and git \
         commit",
        displayed(path)
    )
}

#[cfg(test)]
mod tests;
