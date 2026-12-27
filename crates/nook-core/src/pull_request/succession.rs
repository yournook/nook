//! What a newer answer of GitHub takes over from an earlier one about the same commit.
//!
//! A check that runs again gets another job. Among several checks of a kind, which have one
//! name and one [`CheckSource`], nobody can know which new job runs for which check. So Nook
//! does not guess:
//!
//! 1. A check is an earlier one if it has the same job, or if it is the only one of its kind
//!    now and that one was the only one before.
//! 2. A failed check that is none of those now stays in the list as itself, as it runs again,
//!    for as long as a check of its kind runs. So none counts as failed that did not fail, and
//!    the task is not ready while one runs that may run for it. Of one that took over a
//!    failure and never failed itself, the one that did is what stays.
//! 3. Checks without a job are not told apart from each other. Of those that had failed, as
//!    many stay as GitHub lists fewer failed ones.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::status::{PullRequestCheck, PullRequestCheckOutcome};

/// Who reports a check. It tells apart checks of one name whose jobs have changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CheckSource {
    /// A commit status.
    CommitStatus,
    /// A check run.
    CheckRun {
        /// The app that made it, such as `github-actions`, if an app did.
        app: Option<String>,
        /// The name of the workflow that made it, if one did.
        workflow: Option<String>,
        /// What started the workflow, such as `push`.
        event: Option<String>,
    },
}

/// Says which checks of two answers are of one kind: they have the same name on GitHub, and
/// the same source if that is known of all checks of the name. An older version did not keep
/// it, and GitHub does not show every login the workflow.
pub(super) struct Kinds {
    /// The names of which the source of a check is not known.
    unsure: HashSet<String>,
}

impl Kinds {
    pub(super) fn of(before: &[PullRequestCheck], now: &[PullRequestCheck]) -> Self {
        let all = before.iter().chain(now);
        let unsure = all.filter(|check| check.source.is_none());
        let unsure = unsure.map(|check| check.on_github().to_owned()).collect();
        Self { unsure }
    }

    pub(super) fn same(&self, one: &PullRequestCheck, other: &PullRequestCheck) -> bool {
        let name = one.on_github();
        name == other.on_github() && (self.unsure.contains(name) || one.source == other.source)
    }
}

/// For each check of `now`, where in `before` the one is that it is, if that is certain.
pub(super) fn predecessors(
    before: &[PullRequestCheck],
    now: &[PullRequestCheck],
) -> Vec<Option<usize>> {
    let kinds = Kinds::of(before, now);
    let of = |check: &PullRequestCheck| {
        let mut known = before.iter();
        let same_job = known.position(|known| check.job.is_some() && known.job == check.job);
        same_job.or_else(|| {
            let mut earlier = (0..before.len()).filter(|&at| kinds.same(&before[at], check));
            let is_alone = now.iter().filter(|it| kinds.same(it, check)).count() == 1;
            let (first, second) = (earlier.next(), earlier.next());
            first.filter(|_| is_alone && second.is_none())
        })
    };
    now.iter().map(of).collect()
}

/// The failed checks of `before` that stay in the list beside those of `now`, an answer of
/// GitHub. `same` says which of them `now` still has, as [`predecessors`] gives it.
pub(super) fn kept<'a>(
    before: &'a [PullRequestCheck],
    now: &[PullRequestCheck],
    same: &[Option<usize>],
) -> Vec<&'a PullRequestCheck> {
    let kinds = Kinds::of(before, now);
    // Each failed one without a job that GitHub lists stands for one that had failed.
    let mut listed: Vec<&PullRequestCheck> = { now.iter() }
        .filter(|check| check.job.is_none() && check.outcome == PullRequestCheckOutcome::Failed)
        .collect();
    let mut kept = Vec::new();
    for (at, known) in before.iter().enumerate() {
        if !known.outcome.counts_as_failed() || same.contains(&Some(at)) {
            continue;
        }
        if known.job.is_none()
            && let Some(stands) = listed.iter().position(|it| kinds.same(it, known))
        {
            listed.swap_remove(stands);
        } else if now.iter().any(|check| {
            check.outcome == PullRequestCheckOutcome::Running && kinds.same(check, known)
        }) {
            // One that only took over the failure of another did not fail itself. GitHub
            // can list the one that did again, and it then has an entry of its own.
            let has_entry = |job| {
                let lists =
                    |checks: &[PullRequestCheck]| checks.iter().any(|it| it.job == Some(job));
                lists(now) || (known.runs_for.is_some() && lists(before))
            };
            let did_fail = known.did_fail();
            if !did_fail.job.is_some_and(has_entry) {
                kept.push(did_fail);
            }
        }
    }
    kept
}

#[cfg(test)]
mod tests;
