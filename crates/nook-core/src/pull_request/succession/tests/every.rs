//! Every sequence of three answers of GitHub with up to three checks of one kind, each with
//! each result, and what has to hold after each answer:
//!
//! - Only a check that did fail is named as failed.
//! - The task is not ready while a check runs that can be the rerun of a failed one.
//!
//! Which check that is, this says for itself and not as the code under test does: after a
//! failed check is not listed anymore, any check that runs may be its rerun.

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use super::super::CheckSource;
use crate::pull_request::alike::tell_apart;
use crate::pull_request::event::samples::{sample_pull_request, sample_status};
use crate::pull_request::status::problems;
use crate::pull_request::{Problem, PullRequestCheck, PullRequestCheckOutcome, PullRequestStatus};
use crate::task::TaskState;

use PullRequestCheckOutcome::{CutOff, Failed, Passed, Running};

/// A check as GitHub lists it. The `tag` tells it in this test: the number of its job, or for
/// one without a job a number that no other one has.
#[derive(Clone, Copy, Debug)]
struct Listed {
    tag: u64,
    outcome: PullRequestCheckOutcome,
}

fn is_running(listed: &[Listed]) -> bool {
    listed.iter().any(|check| check.outcome == Running)
}

/// The status that GitHub gives for `listed`, all of one name and source.
fn answered(listed: &[Listed], has_jobs: bool) -> PullRequestStatus {
    let source = if has_jobs {
        CheckSource::CheckRun {
            app: Some("github-actions".to_owned()),
            workflow: Some("CI".to_owned()),
            event: Some("push".to_owned()),
        }
    } else {
        CheckSource::CommitStatus
    };
    let check = |listed: &Listed| PullRequestCheck {
        name: "test".to_owned(),
        alike: None,
        source: Some(source.clone()),
        runs_for: None,
        outcome: listed.outcome,
        url: None,
        job: has_jobs.then_some(listed.tag),
        // Nothing compares it, so it keeps the tag also of one that has no job.
        log: Some(PathBuf::from(listed.tag.to_string())),
        job_end: None,
    };
    let mut checks: Vec<_> = listed.iter().map(check).collect();
    tell_apart(&mut checks);
    PullRequestStatus {
        reviews: Vec::new(),
        comments: Vec::new(),
        checks,
        ..sample_status()
    }
}

fn tag(check: &PullRequestCheck) -> u64 {
    let log = check.log.as_ref().unwrap();
    log.to_str().unwrap().parse().unwrap()
}

/// What is known after some answers.
#[derive(Clone)]
struct Seen {
    listed: Vec<Listed>,
    shown: Option<PullRequestStatus>,
    /// The tags of those that GitHub ever listed as failed.
    failed: HashSet<u64>,
    /// The tags of those that were the only one, after the only one had failed.
    only_reruns: HashSet<u64>,
    /// For checks with jobs, those that can be the rerun of a failed one that is gone.
    reruns: BTreeSet<u64>,
    /// For checks without jobs, whether one that runs can be such a rerun.
    may_be_rerun: bool,
}

impl Seen {
    /// All that a later answer is taken in with and checked against. Two sequences that agree
    /// in it go on in the same way.
    fn known(&self) -> String {
        let shown = self.shown.iter().flat_map(|status| &status.checks);
        let shown = shown.flat_map(|check| [Some(check), check.runs_for.as_deref()]);
        let shown = shown.flatten().map(tag);
        let listed = self.listed.iter().map(|check| check.tag);
        // Only the tags of these can be named later, or of new ones.
        let there: BTreeSet<u64> = shown.chain(listed).collect();
        let of = |tags: &HashSet<u64>| {
            let there = there.iter().filter(|tag| tags.contains(tag));
            there.copied().collect::<Vec<_>>()
        };
        format!(
            "{:?} {:?} {:?} {} {:?} {:?}",
            self.listed,
            self.shown,
            self.reruns,
            self.may_be_rerun,
            of(&self.failed),
            of(&self.only_reruns)
        )
    }
}

/// Takes in the next answer, and fails if what is shown then breaks a rule.
fn take(seen: &Seen, listed: Vec<Listed>, has_jobs: bool, so_far: &dyn Fn() -> String) -> Seen {
    let answer = answered(&listed, has_jobs);
    let shown = match &seen.shown {
        Some(before) => answer.after(before),
        None => answer,
    };

    let mut failed = seen.failed.clone();
    let of_answer = listed.iter().filter(|check| check.outcome == Failed);
    failed.extend(of_answer.map(|check| check.tag));

    let had_failed = || { seen.listed.iter() }.filter(|check| check.outcome == Failed);
    let running = { listed.iter() }.filter(|check| check.outcome == Running);
    let mut reruns = BTreeSet::new();
    for gone in had_failed()
        .map(|check| check.tag)
        .chain(seen.reruns.clone())
    {
        match listed.iter().find(|check| check.tag == gone) {
            // Its own job, which runs on.
            Some(still) if seen.reruns.contains(&gone) && still.outcome == Running => {
                reruns.insert(gone);
            }
            Some(_) => {}
            None => reruns.extend(running.clone().map(|check| check.tag)),
        }
    }
    let may_be_rerun = is_running(&listed) && (seen.may_be_rerun || had_failed().next().is_some());

    let shown_before = seen.shown.as_ref().map_or(&[][..], |status| &status.checks);
    let as_failed: Vec<&PullRequestCheck> = { shown.checks.iter() }
        .filter(|check| check.outcome.counts_as_failed())
        .collect();
    // The only one of its kind, after the only one had failed, runs for that one, and stays
    // that rerun as long as GitHub lists it.
    let mut only_reruns = seen.only_reruns.clone();
    if listed.len() == 1 && shown_before.len() == 1 && shown_before[0].outcome.counts_as_failed() {
        only_reruns.insert(listed[0].tag);
    }
    for check in &as_failed {
        let is_listed = listed.iter().any(|it| it.tag == tag(check));
        assert!(
            failed.contains(&tag(check)) || is_listed && only_reruns.contains(&tag(check)),
            "{} is named as failed: {}",
            tag(check),
            so_far()
        );
    }

    let is_waiting = if has_jobs {
        !reruns.is_empty()
    } else {
        may_be_rerun
    };
    assert!(!is_waiting || !as_failed.is_empty(), "ready: {}", so_far());

    // What GitHub lists is shown, and nothing else once none of it runs.
    let tags: Vec<u64> = shown.checks.iter().map(tag).collect();
    assert!(
        listed.iter().all(|check| tags.contains(&check.tag)),
        "{}",
        so_far()
    );
    if !is_running(&listed) {
        assert_eq!(tags.len(), listed.len(), "{}", so_far());
    }

    // What a person is told and what a fix gets are these.
    let pull_request = sample_pull_request();
    let found = problems(TaskState::Passed, None, Some(&pull_request), Some(&shown));
    let of_problems = found.into_iter().find_map(|problem| match problem {
        Problem::ChecksFailed(told) => Some(told),
        _ => None,
    });
    let expected: Vec<&str> = as_failed.iter().map(|check| check.name.as_str()).collect();
    assert_eq!(of_problems.unwrap_or_default(), expected, "{}", so_far());

    Seen {
        listed,
        shown: Some(shown),
        failed,
        only_reruns,
        reruns,
        may_be_rerun,
    }
}

/// Every list of at most `most` of the `results`, in every order.
fn lists(results: &[PullRequestCheckOutcome], most: usize) -> Vec<Vec<PullRequestCheckOutcome>> {
    let mut all = vec![Vec::new()];
    let mut last = all.clone();
    for _ in 0..most {
        let longer = last.iter().flat_map(|list| {
            let with = |&result| [&list[..], &[result]].concat();
            results.iter().map(with)
        });
        last = longer.collect();
        all.extend(last.clone());
    }
    all
}

/// Checks that are listed for the first time in the answer `step`.
fn new(results: &[PullRequestCheckOutcome], step: u64) -> Vec<Listed> {
    let tags = 10 * step..;
    let listed = tags.zip(results);
    listed
        .map(|(tag, &outcome)| Listed { tag, outcome })
        .collect()
}

/// Every answer with jobs that can come after `before`: each job of it is gone or stays, with
/// the same result unless it ran, and new ones come.
fn next_with_jobs(
    before: &[Listed],
    step: u64,
    results: &[PullRequestCheckOutcome],
) -> Vec<Vec<Listed>> {
    let mut staying = vec![Vec::new()];
    for check in before {
        let now = if check.outcome == Running {
            results.to_vec()
        } else {
            vec![check.outcome]
        };
        let with: Vec<Vec<Listed>> = { staying.iter() }
            .flat_map(|list| {
                let with = |&outcome| [&list[..], &[Listed { outcome, ..*check }]].concat();
                now.iter().map(with)
            })
            .collect();
        staying.extend(with);
    }
    let with_new = staying.iter().flat_map(|list| {
        let added = lists(results, 3 - list.len());
        added
            .into_iter()
            .map(|added| [&list[..], &new(&added, step)].concat())
    });
    with_new.collect()
}

/// Takes in every sequence of three answers, where `next` gives those that can follow.
fn every_three(has_jobs: bool, next: &dyn Fn(&Seen, u64) -> Vec<Vec<Listed>>) {
    let nothing = Seen {
        listed: Vec::new(),
        shown: None,
        failed: HashSet::new(),
        only_reruns: HashSet::new(),
        reruns: BTreeSet::new(),
        may_be_rerun: false,
    };
    let mut followed = HashSet::new();
    for first in next(&nothing, 1) {
        let one = take(&nothing, first.clone(), has_jobs, &|| format!("{first:?}"));
        for second in next(&one, 2) {
            let said = || format!("{first:?} then {second:?}");
            let two = take(&one, second.clone(), has_jobs, &said);
            if !followed.insert(two.known()) {
                continue;
            }
            for third in next(&two, 3) {
                let said = || format!("{first:?} then {second:?} then {third:?}");
                take(&two, third.clone(), has_jobs, &said);
            }
        }
    }
}

#[test]
fn every_three_answers_of_checks_with_jobs() {
    let results = [Running, Passed, Failed, CutOff];
    every_three(true, &|seen, step| {
        next_with_jobs(&seen.listed, step, &results)
    });
}

#[test]
fn every_three_answers_of_checks_without_a_job() {
    let results = lists(&[Running, Passed, Failed, CutOff], 3);
    every_three(false, &|_, step| {
        results.iter().map(|list| new(list, step)).collect()
    });
}
