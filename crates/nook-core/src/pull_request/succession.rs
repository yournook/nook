//! What a newer answer of GitHub takes over from an earlier one about the same commit.
//!
//! A check that runs again gets another job, and nobody can know which new job runs for which
//! check. So a failure never moves to another job, and of an earlier answer only the checks
//! that did fail are remembered:
//!
//! 1. A check is an earlier failed one if it has the same job. If it runs now, it runs again.
//! 2. A failed check that is none of those now stays in the list as itself, as it runs again,
//!    for as long as a check of its kind runs. Checks of a kind have one name and one
//!    [`CheckSource`].
//! 3. Without a job, a check is an earlier failed one of its kind if it has the same address.
//!    Then each one left that GitHub lists as failed stands for one that had failed.
//!
//! The list has every check that GitHub lists, and then those that are kept. Whatever decides
//! something reads all of it. A person reads it with [`PullRequestStatus::shown_checks`].

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::status::{PullRequestCheck, PullRequestCheckOutcome, PullRequestStatus};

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

/// For each check of `now`, where in `before` the failed one is that it is, if it is one.
fn failed_before(
    kinds: &Kinds,
    before: &[PullRequestCheck],
    now: &[PullRequestCheck],
) -> Vec<Option<usize>> {
    let failed = |at: usize| before[at].outcome.counts_as_failed();
    let same_job = |check: &PullRequestCheck| {
        check.job?;
        (0..before.len()).find(|&at| failed(at) && before[at].job == check.job)
    };
    let mut same: Vec<Option<usize>> = now.iter().map(same_job).collect();

    let is_alone = |check: &PullRequestCheck| {
        let at_address = now.iter().filter(|it| it.url == check.url);
        at_address.filter(|it| kinds.same(it, check)).count() == 1
    };
    let is_failed = |check: &PullRequestCheck| check.outcome == PullRequestCheckOutcome::Failed;
    // Those at the address of a failed one first, so that no other one takes it.
    for by_address in [true, false] {
        for (at, check) in now.iter().enumerate() {
            if check.job.is_some() || same[at].is_some() {
                continue;
            }
            same[at] = (0..before.len()).find(|&it| {
                let known = &before[it];
                let is_it = if by_address {
                    known.url == check.url
                        && (is_failed(check) || check.url.is_some() && is_alone(check))
                } else {
                    is_failed(check)
                };
                is_it
                    && failed(it)
                    && known.job.is_none()
                    && kinds.same(known, check)
                    && !same.contains(&Some(it))
            });
        }
    }
    same
}

/// The checks to list after `now`, an answer of GitHub, if `before` was listed until now.
pub(super) fn followed(
    before: &[PullRequestCheck],
    mut now: Vec<PullRequestCheck>,
) -> Vec<PullRequestCheck> {
    let kinds = Kinds::of(before, &now);
    let same = failed_before(&kinds, before, &now);
    let runs = |check: &PullRequestCheck| check.outcome == PullRequestCheckOutcome::Running;
    let gone = before.iter().enumerate();
    let gone = gone.filter(|(at, check)| {
        check.outcome.counts_as_failed()
            && !same.contains(&Some(*at))
            && now.iter().any(|it| runs(it) && kinds.same(it, check))
    });
    let kept: Vec<PullRequestCheck> = gone
        .map(|(_, check)| PullRequestCheck {
            outcome: PullRequestCheckOutcome::RunningAgain,
            kept: true,
            ..check.clone()
        })
        .collect();

    for (check, same) in now.iter_mut().zip(&same) {
        if same.is_some() && runs(check) {
            check.outcome = PullRequestCheckOutcome::RunningAgain;
        }
    }
    now.extend(kept);
    now
}

impl PullRequestStatus {
    /// The checks as a person reads them, each with its name there. Where one check of a kind
    /// is kept, and the only other one of its kind runs, both are one entry: the kept one, in
    /// the place of the one that runs. What decides something reads [`Self::checks`].
    #[must_use]
    pub fn shown_checks(&self) -> Vec<(&str, &PullRequestCheck)> {
        let checks = &self.checks;
        let kinds = Kinds::of(checks, &[]);
        // The kept one that `check` is one entry with, if it is with one.
        let one_entry = |check: &PullRequestCheck| {
            let of_kind: Vec<_> = checks.iter().filter(|it| kinds.same(it, check)).collect();
            let [one, other] = of_kind[..] else {
                return None;
            };
            let both = [(one, other), (other, one)].into_iter();
            let mut found = both.filter(|(kept, runs)| {
                kept.kept && runs.outcome == PullRequestCheckOutcome::Running
            });
            found.next().map(|(kept, _)| kept)
        };
        let entries = checks.iter().filter_map(|check| match one_entry(check) {
            None => Some(check),
            // It comes where the one that runs is, so not where it is itself.
            Some(kept) => (!check.kept).then_some(kept),
        });
        let entries: Vec<&PullRequestCheck> = entries.collect();
        let named = entries.iter().map(|&check| {
            // The one that is left of two has no other one to be told apart from.
            let so_named = entries
                .iter()
                .filter(|it| it.on_github() == check.on_github());
            let is_alone = so_named.count() == 1;
            let name = if is_alone {
                check.on_github()
            } else {
                &check.name
            };
            (name, check)
        });
        named.collect()
    }
}

#[cfg(test)]
mod tests;
