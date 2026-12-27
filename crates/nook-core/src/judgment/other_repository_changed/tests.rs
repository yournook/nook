use super::super::tests::facts;
use super::detect;
use crate::event::{DiffSummary, Signal, SignalKind, Subject};
use crate::judgment::{Facts, signals};
use crate::reach::RepoChanged;
use crate::reach::event::samples::sample_changed;

#[test]
fn every_clone_that_changed_is_a_signal_that_names_it_and_the_run() {
    let [changed, unknown] = &sample_changed()[..] else {
        panic!("there are two")
    };
    let others_changed = [(1, changed.clone()), (3, unknown.clone())];
    let nothing = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: Vec::new(),
    };
    let found = facts(&nothing, |facts| {
        detect(&Facts {
            others_changed: &others_changed,
            ..*facts
        })
    });

    let signal = |(run, repo): &(u32, RepoChanged)| Signal {
        kind: SignalKind::OtherRepositoryChanged,
        subject: Some(Subject::Repository(repo.in_short(*run))),
        detail: repo.describe(*run),
    };
    assert_eq!(found, others_changed.each_ref().map(signal));
}

/// The details find a signal by its content, so the keys would never get past two equal ones. A run
/// has two agents if the conversation of the first one was gone.
#[test]
fn two_agents_that_left_a_clone_in_the_same_way_are_one_signal() {
    let [changed, unknown] = &sample_changed()[..] else {
        panic!("there are two")
    };
    let of_run = |run| [(run, unknown.clone()), (run, changed.clone())];
    let others_changed = [of_run(1), of_run(1), of_run(2)].concat();
    let nothing = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: Vec::new(),
    };
    let found = facts(&nothing, |facts| {
        signals(&Facts {
            others_changed: &others_changed,
            ..*facts
        })
    });
    let details: Vec<_> = { found.into_iter() }
        .filter(|signal| signal.kind == SignalKind::OtherRepositoryChanged)
        .map(|signal| signal.detail)
        .collect();
    let expected = [1, 2].map(|run| [changed.describe(run), unknown.describe(run)]);
    assert_eq!(details.len(), 4, "{details:?}");
    assert!(
        expected
            .as_flattened()
            .iter()
            .all(|one| details.contains(one))
    );
}
