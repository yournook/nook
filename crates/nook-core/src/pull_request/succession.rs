//! Which check of one answer of GitHub each check of a newer answer about the same commit is,
//! or took the place of.
//!
//! A check that runs again gets another job, and a commit status mostly another address. It is
//! decided for a whole answer at once, so that no earlier check passes on what is known of it
//! to two newer ones:
//!
//! 1. What is certainly the same: the same job, and without a job the same address.
//! 2. What is left, among those of one name and one [`CheckSource`]: if all that are gone had
//!    failed, and no more are new than are gone, each new one runs for one of them.
//! 3. Otherwise it is not known which one took the place of a failed one. That one stays in
//!    the list, as it runs again, as long as a check of its name and source runs. So the task
//!    never looks ready, and no check counts as failed of which that is not known.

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

/// What a newer answer takes over from an earlier one.
pub(super) struct Succession<'a> {
    /// For each newer check, whether it is one that failed, or runs for one.
    pub(super) failed: Vec<bool>,
    /// For each newer check, the one that it certainly is, or else the failed ones that it can
    /// be.
    pub(super) can_be: Vec<Vec<&'a PullRequestCheck>>,
    /// The failed ones of which it is not known which check took their place.
    pub(super) open: Vec<&'a PullRequestCheck>,
}

/// What `outcome` is in an answer of GitHub, which does not say that something runs again.
fn listed(outcome: PullRequestCheckOutcome) -> PullRequestCheckOutcome {
    match outcome {
        PullRequestCheckOutcome::RunningAgain => PullRequestCheckOutcome::Running,
        outcome => outcome,
    }
}

/// For each check of `now`, the one of `before` that it certainly is, by their positions.
fn certainly(
    kinds: &Kinds,
    before: &[PullRequestCheck],
    now: &[PullRequestCheck],
) -> Vec<Option<usize>> {
    let at_one_place = |one: &PullRequestCheck, other: &PullRequestCheck| {
        one.job.is_none() && other.job.is_none() && one.url == other.url && kinds.same(one, other)
    };
    let same_job = |check: &PullRequestCheck| {
        let mut before = before.iter();
        before.position(|known| check.job.is_some() && known.job == check.job)
    };
    let mut is: Vec<Option<usize>> = now.iter().map(same_job).collect();
    // Also the same result: which of several of those it is changes nothing.
    for (new, check) in now.iter().enumerate() {
        let found = before.iter().enumerate().position(|(old, known)| {
            !is.contains(&Some(old))
                && at_one_place(check, known)
                && listed(known.outcome) == listed(check.outcome)
        });
        is[new] = is[new].or(found);
    }
    // Another result: only if there is just one that it can be, and one that can be that.
    for (new, check) in now.iter().enumerate() {
        if is[new].is_some() {
            continue;
        }
        let olds = { before.iter().enumerate() }
            .filter(|&(old, known)| !is.contains(&Some(old)) && at_one_place(check, known));
        let olds: Vec<usize> = olds.map(|(old, _)| old).collect();
        let news = { now.iter().zip(&is) }
            .filter(|(other, found)| found.is_none() && at_one_place(check, other));
        if let [old] = olds[..]
            && news.count() == 1
        {
            is[new] = Some(old);
        }
    }
    is
}

/// What `now` takes over from `before`, both checks of one commit.
pub(super) fn succession<'a>(
    before: &'a [PullRequestCheck],
    now: &[PullRequestCheck],
) -> Succession<'a> {
    let kinds = Kinds::of(before, now);
    let is = certainly(&kinds, before, now);
    let known = |new: usize| is[new].map(|old| &before[old]);
    let mut failed: Vec<bool> = (0..now.len())
        .map(|new| known(new).is_some_and(|known| known.outcome.counts_as_failed()))
        .collect();
    let mut can_be: Vec<Vec<&PullRequestCheck>> = (0..now.len())
        .map(|new| known(new).into_iter().collect())
        .collect();

    let gone: Vec<&PullRequestCheck> = { before.iter().enumerate() }
        .filter(|&(old, _)| !is.contains(&Some(old)))
        .map(|(_, known)| known)
        .collect();
    let mut open = Vec::new();
    for (first, one) in gone.iter().enumerate() {
        // Each kind once.
        if gone[..first].iter().any(|other| kinds.same(one, other)) {
            continue;
        }
        let of_its_kind = gone.iter().filter(|other| kinds.same(one, other));
        let (lost, others): (Vec<&PullRequestCheck>, Vec<_>) =
            of_its_kind.partition(|known| known.outcome.counts_as_failed());
        let new: Vec<usize> = (0..now.len())
            .filter(|&new| is[new].is_none() && kinds.same(one, &now[new]))
            .collect();
        let run_for_them = others.is_empty() && new.len() <= lost.len();
        for &new in &new {
            can_be[new].clone_from(&lost);
            failed[new] = run_for_them;
        }
        let is_running = |check: &PullRequestCheck| {
            check.outcome == PullRequestCheckOutcome::Running && kinds.same(one, check)
        };
        if now.iter().any(is_running) {
            let passed_on = if run_for_them { new.len() } else { 0 };
            open.extend(lost.into_iter().skip(passed_on));
        }
    }
    Succession {
        failed,
        can_be,
        open,
    }
}

#[cfg(test)]
mod tests;
