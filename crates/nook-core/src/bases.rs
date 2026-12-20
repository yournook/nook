//! Which commit the changes of a task are compared with.
//!
//! That is the commit that the task branch started at, until the task branch merges its
//! base branch, for example to solve a conflict of the pull request. What others changed
//! there would then count as changes of the task.
//!
//! Nothing that the agent says or leaves in the repository decides which part of a merge
//! is from the base branch: no message, no ref, and no parent of the merge. Nook takes the
//! hashes of the base branch that GitHub told it, which are in the events, and looks for
//! the newest commit that one of them and the task have in common. Such a commit is on the
//! base branch on GitHub, whatever the agent did, so a change of the agent is always
//! counted. If the agent merges something that GitHub has not named, that counts as a
//! change of the task too.

use std::path::Path;

use crate::Error;
use crate::event::{Event, RecordedEvent};
use crate::git::git;
use crate::task_git::TaskGit;

/// A cache in the repository that says which parents a commit has. The agent can write it.
const NO_CACHE: &str = "core.commitGraph=false";

/// The commits of the base branch that GitHub named while the task had a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Bases(Vec<String>);

impl Bases {
    /// Reads `events`, which are those of one task.
    pub(crate) fn read(events: &[RecordedEvent]) -> Self {
        let mut named: Vec<String> = Vec::new();
        for recorded in events {
            if let Event::PullRequestObserved(status) = &recorded.event
                && let Some(commit) = &status.base_commit
                && !named.contains(commit)
            {
                named.push(commit.clone());
            }
        }
        Self(named)
    }

    /// Those that the repository `repo` has.
    pub(crate) fn on_github(&self, repo: &Path) -> Result<Vec<String>, Error> {
        let mut found = Vec::new();
        for commit in &self.0 {
            if has_commit(repo, commit)? {
                found.push(commit.clone());
            }
        }
        Ok(found)
    }

    /// The commit to compare the worktree of `git` with: the newest one of the base
    /// branch that it has merged, or else `start`, at which the task branch started. A
    /// merge that is not committed yet counts.
    pub(crate) fn merged(&self, git: &TaskGit, start: &str) -> Result<String, Error> {
        let mut heads = vec!["HEAD"];
        let merging = ["rev-parse", "--verify", "--quiet", "MERGE_HEAD^{commit}"];
        if git.find(&merging)?.is_some() {
            heads.push("MERGE_HEAD");
        }
        let mut newest = start.to_owned();
        for named in &self.0 {
            if git.find(&["cat-file", "-e", named])?.is_none() {
                continue;
            }
            // The last commit that `named` and a merge of the heads have in common.
            let mut args = vec!["-c", NO_CACHE, "merge-base", named];
            args.extend(&heads);
            let Some(common) = git.find(&args)? else {
                continue;
            };
            let common = common.trim();
            let is_newer = [
                "-c",
                NO_CACHE,
                "merge-base",
                "--is-ancestor",
                &newest,
                common,
            ];
            if git.find(&is_newer)?.is_some() {
                common.clone_into(&mut newest);
            }
        }
        Ok(newest)
    }
}

/// Whether the repository `repo` has `commit`.
pub(crate) fn has_commit(repo: &Path, commit: &str) -> Result<bool, Error> {
    git(repo, &["cat-file", "-e", commit]).map(|found| found.is_some())
}

/// Whether `commit` has `ancestor` in its history. The repository `repo` has both.
pub(crate) fn is_ancestor(repo: &Path, ancestor: &str, commit: &str) -> Result<bool, Error> {
    git(repo, &["merge-base", "--is-ancestor", ancestor, commit]).map(|found| found.is_some())
}
