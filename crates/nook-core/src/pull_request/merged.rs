//! Whether what was merged is all of a task, and nothing that a person took out of it.

use std::path::Path;

use crate::Error;
use crate::bases::is_ancestor;
use crate::branch::resolve_branch;
use crate::by_hand::contained;
use crate::event::PullRequest;
use crate::task::Task;
use crate::task::history::History;

/// What is known about a merged pull request without what was merged.
pub(crate) struct Merged<'a> {
    repo: &'a Path,
    pull_request: &'a PullRequest,
    /// The commit of the task.
    commit: &'a str,
    /// The commits that the task had once, and that neither its commit nor its branch has now.
    taken_out: Vec<&'a str>,
}

impl<'a> Merged<'a> {
    /// Looks at `task`, which has a commit, before its `pull_request` is said to have all of it.
    /// `None` without a commit.
    ///
    /// # Errors
    ///
    /// Fails if Git cannot read the branch of the task in the repository `repo`. That is in the way of
    /// a drop too, so it is not [`Error::MergeUnknown`].
    pub(crate) fn new(
        repo: &'a Path,
        (task, history): (&'a Task, &'a History),
        pull_request: &'a PullRequest,
    ) -> Result<Option<Self>, Error> {
        let Some(commit) = task.commit.as_deref() else {
            return Ok(None);
        };
        let taken_out = match resolve_branch(repo, &task.branch) {
            // A person who deletes the merged branch takes nothing out of the task.
            Err(Error::BranchNotFound { .. }) => Vec::new(),
            branch => {
                let mut own = history.own_commits();
                let kept = contained(repo, &own, &[commit, &branch?])?;
                own.retain(|commit| !kept.contains(*commit));
                own
            }
        };
        Ok(Some(Self {
            repo,
            pull_request,
            commit,
            taken_out,
        }))
    }

    /// Whether only what was merged can say what is in it. Nook knows that what it recorded for the
    /// pull request was pushed there.
    pub(crate) fn needs_what_was_merged(&self) -> bool {
        self.pull_request.commit != self.commit || !self.taken_out.is_empty()
    }

    /// Whether the pull request, whose last commit was `merged`, has the commit of the task, whoever
    /// pushed that. This is the only place that decides that.
    ///
    /// # Errors
    ///
    /// Fails if it was also merged with something that was taken out of the task: Nook never forces a
    /// push, so that stays in the pull request. Fails too if Git cannot tell, for example because the
    /// repository does not have `merged` and [needs it](Self::needs_what_was_merged).
    pub(crate) fn has_all(&self, merged: &str) -> Result<bool, Error> {
        let unknown = |error| unknown(self.pull_request, error);
        let is_known = self.pull_request.commit == self.commit;
        if !is_known && !is_ancestor(self.repo, self.commit, merged).map_err(unknown)? {
            return Ok(false);
        }
        let more = contained(self.repo, &self.taken_out, &[merged]).map_err(unknown)?;
        match self.taken_out.iter().find(|commit| more.contains(**commit)) {
            Some(commit) => Err(Error::MergedWithMore {
                number: self.pull_request.number,
                commit: (*commit).to_owned(),
            }),
            None => Ok(true),
        }
    }
}

/// `error`, because of which nobody knows whether `pull_request` was merged with all of its task.
pub(crate) fn unknown(pull_request: &PullRequest, error: Error) -> Error {
    Error::MergeUnknown {
        number: pull_request.number,
        source: error.into(),
    }
}
