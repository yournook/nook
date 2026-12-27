//! Every sequence of three answers of GitHub with checks of one kind, each with each result,
//! up to three in the first answer and two in each later one, and what has to hold after each
//! answer:
//!
//! - Only a check that did fail is named as failed.
//! - The task is not ready while a check runs that can be the rerun of a failed one.
//! - No failure is there twice.
//! - Every check that GitHub lists is in the list.
//!
//! The first answer can also be what an older version stored, with checks that run again. A job
//! that failed can run again, and checks without a job can have one of two addresses.
//!
//! Which check that is, this says for itself and not as the code under test does. A job is one
//! check. Without a job, only the address tells that two are one, so after a failed one any
//! check that runs may be its rerun.

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use super::super::CheckSource;
use crate::pull_request::alike::tell_apart;
use crate::pull_request::event::samples::{sample_pull_request, sample_status};
use crate::pull_request::status::problems;
use crate::pull_request::{Problem, PullRequestCheck, PullRequestCheckOutcome, PullRequestStatus};
use crate::task::TaskState;

use PullRequestCheckOutcome::{CutOff, Failed, Passed, Running, RunningAgain};

/// A check as GitHub lists it. The `tag` tells it in this test: the number of its job, or for
/// one without a job a number that no other one has.
#[derive(Clone, Copy, Debug)]
struct Listed {
    tag: u64,
    outcome: PullRequestCheckOutcome,
    address: Option<u8>,
}

fn is_running(listed: &[Listed]) -> bool {
    listed
        .iter()
        .any(|check| matches!(check.outcome, Running | RunningAgain))
}

/// The status that GitHub gives for `listed`, all of one name and source. One with a check
/// that runs again is what an older version stored, which did not keep the source.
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
    let is_old = listed.iter().any(|check| check.outcome == RunningAgain);
    let check = |listed: &Listed| PullRequestCheck {
        name: "test".to_owned(),
        alike: None,
        source: (!is_old).then(|| source.clone()),
        outcome: listed.outcome,
        kept: false,
        url: listed.address.map(|address| address.to_string()),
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
#[derive(Clone, Default)]
struct Seen {
    listed: Vec<Listed>,
    shown: Option<PullRequestStatus>,
    /// The tags of those that did fail.
    failed: HashSet<u64>,
    /// Of jobs, those that did fail and are not over.
    open: BTreeSet<u64>,
    /// Without jobs, the addresses at which a failed one may not be over.
    open_at: BTreeSet<Option<u8>>,
}

impl Seen {
    fn shown(&self) -> &[PullRequestCheck] {
        self.shown.as_ref().map_or(&[], |status| &status.checks)
    }

    /// All that a later answer is taken in with and checked against, with the tags and the
    /// addresses numbered in the order in which they come up. Only whether two are equal
    /// counts, new tags differ from all of them, and each address comes with each result. So
    /// two sequences that agree in it go on in the same way.
    fn known(&self) -> String {
        let (mut tags, mut addresses) = (Vec::new(), Vec::new());
        let mut tag_of = |check: u64| number(&mut tags, check);
        let mut address_of =
            |address: Option<String>| address.map(|address| number(&mut addresses, address));
        let shown: Vec<_> = { self.shown().iter() }
            .map(|check| {
                let failed = self.failed.contains(&tag(check));
                let address = address_of(check.url.clone());
                let has_source = check.source.is_some();
                (
                    tag_of(tag(check)),
                    check.outcome,
                    address,
                    (has_source, check.kept, failed),
                )
            })
            .collect();
        let listed: Vec<_> = { self.listed.iter() }
            .map(|check| {
                let failed = self.failed.contains(&check.tag);
                let address = address_of(check.address.map(|it| it.to_string()));
                (tag_of(check.tag), check.outcome, address, failed)
            })
            .collect();
        let open: BTreeSet<_> = self.open.iter().map(|&it| tag_of(it)).collect();
        let open_at: BTreeSet<_> = { self.open_at.iter() }
            .map(|address| address_of(address.map(|it| it.to_string())))
            .collect();
        format!("{shown:?} {listed:?} {open:?} {open_at:?}")
    }
}

/// Where `item` is in `seen`, which it is added to if it is new.
fn number<T: PartialEq>(seen: &mut Vec<T>, item: T) -> usize {
    seen.iter().position(|it| *it == item).unwrap_or_else(|| {
        seen.push(item);
        seen.len() - 1
    })
}

/// The jobs of those that did fail and are not over after `listed`.
fn open_jobs(before: &BTreeSet<u64>, listed: &[Listed]) -> BTreeSet<u64> {
    let has_failed = |check: &&Listed| matches!(check.outcome, Failed | RunningAgain);
    let failed = listed.iter().filter(has_failed).map(|check| check.tag);
    let all: BTreeSet<u64> = before.iter().copied().chain(failed).collect();
    { all.into_iter() }
        .filter(|&tag| match listed.iter().find(|check| check.tag == tag) {
            Some(check) => !matches!(check.outcome, Passed | CutOff),
            None => is_running(listed),
        })
        .collect()
}

/// The addresses at which a check without a job that did fail may not be over after `listed`.
/// One that GitHub lists as failed can stand for any earlier one.
fn open_addresses(before: &BTreeSet<Option<u8>>, listed: &[Listed]) -> BTreeSet<Option<u8>> {
    let failed: BTreeSet<_> = { listed.iter() }
        .filter(|check| matches!(check.outcome, Failed | RunningAgain))
        .map(|check| check.address)
        .collect();
    if !failed.is_empty() || !is_running(listed) {
        return failed;
    }
    let has_ended = |address: Option<u8>| {
        let at = { listed.iter() }.filter(|check| check.address == address);
        let at: Vec<_> = at.map(|check| check.outcome).collect();
        address.is_some() && matches!(at[..], [Passed | CutOff])
    };
    { before.iter().copied() }
        .filter(|&address| !has_ended(address))
        .collect()
}

/// Takes in the next answer, and fails if what is shown then breaks a rule.
fn take(seen: &Seen, listed: Vec<Listed>, has_jobs: bool, so_far: &dyn Fn() -> String) -> Seen {
    let answer = answered(&listed, has_jobs);
    let shown = match &seen.shown {
        Some(before) => answer.after(before),
        None => answer,
    };
    let as_failed: Vec<&PullRequestCheck> = { shown.checks.iter() }
        .filter(|check| check.outcome.counts_as_failed())
        .collect();
    let failed_before: Vec<&PullRequestCheck> = { seen.shown().iter() }
        .filter(|check| check.outcome.counts_as_failed())
        .collect();

    let mut failed = seen.failed.clone();
    let of_answer =
        { listed.iter() }.filter(|check| matches!(check.outcome, Failed | RunningAgain));
    failed.extend(of_answer.map(|check| check.tag));
    // Without a job, one that runs alone at the address of one that did fail is that one.
    for check in &listed {
        let address = check.address.map(|address| address.to_string());
        let is_alone = { listed.iter() }
            .filter(|it| it.address == check.address)
            .count()
            == 1;
        if !has_jobs
            && check.outcome == Running
            && is_alone
            && address.is_some()
            && failed_before.iter().any(|it| it.url == address)
        {
            failed.insert(check.tag);
        }
    }
    for check in &as_failed {
        assert!(
            failed.contains(&tag(check)),
            "{} is named as failed: {}",
            tag(check),
            so_far()
        );
    }

    let (open, open_at) = if has_jobs {
        (open_jobs(&seen.open, &listed), BTreeSet::new())
    } else {
        (BTreeSet::new(), open_addresses(&seen.open_at, &listed))
    };
    let is_named = |job| as_failed.iter().any(|check| tag(check) == job);
    assert!(open.iter().all(|&job| is_named(job)), "lost: {}", so_far());
    assert!(
        open_at.is_empty() || !as_failed.is_empty(),
        "ready: {}",
        so_far()
    );

    // No failure twice: no check is there twice, and an address that GitHub lists once has no
    // more entries than it had failures, or one.
    let tags: Vec<u64> = shown.checks.iter().map(tag).collect();
    let different: HashSet<u64> = tags.iter().copied().collect();
    assert_eq!(different.len(), tags.len(), "twice: {}", so_far());
    for address in [1, 2].map(|address| Some(address.to_string())) {
        let once = { listed.iter() }
            .filter(|check| check.address.map(|it| it.to_string()) == address)
            .count()
            == 1;
        let there = shown.checks.iter().filter(|check| check.url == address);
        let were = failed_before.iter().filter(|check| check.url == address);
        assert!(
            !once || there.count() <= were.count().max(1),
            "twice at {address:?}: {}",
            so_far()
        );
    }

    // Every check that GitHub lists is in the list. Once none of them runs, nothing else is.
    let all_listed = listed.iter().all(|check| tags.contains(&check.tag));
    assert!(all_listed, "not listed: {}", so_far());
    if !is_running(&listed) {
        assert_eq!(tags.len(), listed.len(), "{}", so_far());
    }

    // A person reads one entry for one that GitHub does not list and the only one it lists,
    // which runs and is not itself one that failed.
    let is_one = tags.len() == 2
        && listed.len() == 1
        && listed[0].outcome == Running
        && !failed.contains(&listed[0].tag);
    let entries = shown.shown_checks().len();
    let expected = if is_one { 1 } else { tags.len() };
    assert_eq!(entries, expected, "entries: {}", so_far());
    if failed_before.len() == 1 && listed.len() == 1 && listed[0].outcome == Running {
        assert_eq!(entries, 1, "two entries: {}", so_far());
    }

    // What a person is told and what a fix gets are these.
    let pull_request = sample_pull_request();
    let found = problems(TaskState::Passed, None, Some(&pull_request), Some(&shown));
    let of_problems = found.into_iter().find_map(|problem| match problem {
        Problem::ChecksFailed(told) => Some(told),
        _ => None,
    });
    let mut expected: Vec<&str> = as_failed.iter().map(|check| check.name.as_str()).collect();
    if is_one && !expected.is_empty() {
        expected = vec!["test"];
    }
    assert_eq!(of_problems.unwrap_or_default(), expected, "{}", so_far());

    Seen {
        listed,
        shown: Some(shown),
        failed,
        open,
        open_at,
    }
}

/// Every list of at most `most` of the `items`, in every order.
fn lists<T: Copy>(items: &[T], most: usize) -> Vec<Vec<T>> {
    let mut all = vec![Vec::new()];
    let mut last = all.clone();
    for _ in 0..most {
        let longer = last.iter().flat_map(|list| {
            let with = |&item| [&list[..], &[item]].concat();
            items.iter().map(with)
        });
        last = longer.collect();
        all.extend(last.clone());
    }
    all
}

/// The results that GitHub gives.
const RESULTS: [PullRequestCheckOutcome; 4] = [Running, Passed, Failed, CutOff];

/// What GitHub or, in the first `step`, an older version can say of a new check.
fn results(step: u64) -> Vec<PullRequestCheckOutcome> {
    let old = (step == 1).then_some(RunningAgain);
    RESULTS.into_iter().chain(old).collect()
}

/// The most checks in the answer `step`. After a list of three, two are already enough for one
/// that stays and a new one, and three in every answer would take a minute.
fn most(step: u64) -> usize {
    if step == 1 { 3 } else { 2 }
}

/// Checks that are listed for the first time in the answer `step`.
fn new(listed: &[(PullRequestCheckOutcome, Option<u8>)], step: u64) -> Vec<Listed> {
    let tags = 10 * step..;
    let listed = tags.zip(listed);
    listed
        .map(|(tag, &(outcome, address))| Listed {
            tag,
            outcome,
            address,
        })
        .collect()
}

/// Every answer with jobs that can come after `before`: each job of it is gone or stays, and
/// new ones come.
fn next_with_jobs(before: &[Listed], step: u64) -> Vec<Vec<Listed>> {
    let mut staying = vec![Vec::new()];
    for check in before {
        let now = match check.outcome {
            Running | RunningAgain => RESULTS.to_vec(),
            Failed => vec![Failed, Running],
            ended => vec![ended],
        };
        let with: Vec<Vec<Listed>> = { staying.iter() }
            .flat_map(|list| {
                let with = |&outcome| [&list[..], &[Listed { outcome, ..*check }]].concat();
                now.iter().map(with)
            })
            .collect();
        staying.extend(with);
    }
    let items: Vec<_> = results(step).into_iter().map(|it| (it, None)).collect();
    staying.retain(|list| list.len() <= most(step));
    let with_new = staying.iter().flat_map(|list| {
        let added = lists(&items, most(step) - list.len());
        added
            .into_iter()
            .map(|added| [&list[..], &new(&added, step)].concat())
    });
    with_new.collect()
}

/// Takes in every sequence of three answers, where `next` gives those that can follow.
fn every_three(has_jobs: bool, next: &dyn Fn(&Seen, u64) -> Vec<Vec<Listed>>) {
    let nothing = Seen::default();
    // Each state is followed once, after one answer and after two.
    let (mut after_one, mut after_two) = (HashSet::new(), HashSet::new());
    for first in next(&nothing, 1) {
        let one = take(&nothing, first.clone(), has_jobs, &|| format!("{first:?}"));
        if !after_one.insert(one.known()) {
            continue;
        }
        for second in next(&one, 2) {
            let said = || format!("{first:?} then {second:?}");
            let two = take(&one, second.clone(), has_jobs, &said);
            if !after_two.insert(two.known()) {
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
    every_three(true, &|seen, step| next_with_jobs(&seen.listed, step));
}

#[test]
fn every_three_answers_of_checks_without_a_job() {
    every_three(false, &|_, step| {
        let items: Vec<_> = results(step).into_iter().map(|it| (it, None)).collect();
        let all = lists(&items, most(step));
        all.iter().map(|list| new(list, step)).collect()
    });
}

#[test]
fn every_three_answers_of_checks_without_a_job_at_two_addresses() {
    // A check that was cut off is to these rules as one that passed. Two checks in each answer
    // are enough for two at one address and one at each.
    every_three(false, &|_, step| {
        let results = results(step).into_iter().filter(|&it| it != CutOff);
        let items: Vec<_> = results
            .flat_map(|it| [(it, Some(1)), (it, Some(2))])
            .collect();
        let all = lists(&items, 2);
        all.iter().map(|list| new(list, step)).collect()
    });
}
