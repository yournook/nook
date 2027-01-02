use super::MergeQueue::{self, NotQueued};
use crate::pull_request::event::samples::sample_status;
use crate::pull_request::{PullRequestState, PullRequestStatus};

fn queued(id: &str, commit: &str) -> MergeQueue {
    MergeQueue::Queued {
        id: id.to_owned(),
        commit: commit.to_owned(),
    }
}

fn taken_out(id: &str, commit: &str) -> MergeQueue {
    MergeQueue::TakenOut {
        id: id.to_owned(),
        commit: commit.to_owned(),
        reason: None,
    }
}

fn by_person(id: &str, commit: &str) -> MergeQueue {
    MergeQueue::TakenOutByPerson {
        id: id.to_owned(),
        commit: commit.to_owned(),
    }
}

/// GitHub says all of this only about the last commit of the branch, which is `new` here.
#[test]
fn what_the_queue_did_is_about_the_commit_that_was_queued() {
    let at = |commit: &str, merge_queue| PullRequestStatus {
        commit: commit.to_owned(),
        merge_queue,
        ..sample_status()
    };
    for (known, said, expected) in [
        (queued("1", "old"), queued("1", "new"), queued("1", "old")),
        (queued("1", "old"), queued("2", "new"), queued("2", "new")),
        (
            queued("1", "old"),
            taken_out("3", "new"),
            taken_out("3", "old"),
        ),
        (
            taken_out("3", "old"),
            taken_out("3", "new"),
            taken_out("3", "old"),
        ),
        (
            taken_out("3", "old"),
            taken_out("4", "new"),
            taken_out("4", "new"),
        ),
        (
            taken_out("3", "old"),
            queued("2", "new"),
            queued("2", "new"),
        ),
        (queued("1", "old"), NotQueued, NotQueued),
        (
            queued("1", "old"),
            by_person("4", "new"),
            by_person("4", "old"),
        ),
        (
            by_person("4", "old"),
            by_person("4", "new"),
            by_person("4", "old"),
        ),
        (
            by_person("4", "old"),
            by_person("5", "new"),
            by_person("5", "new"),
        ),
    ] {
        let now = at("new", said).after(&at("old", known));
        assert_eq!((&*now.commit, now.merge_queue), ("new", expected));
    }

    let merged = PullRequestStatus {
        state: PullRequestState::Merged,
        ..at("new", NotQueued)
    };
    let first = merged.clone().after(&at("old", queued("1", "old")));
    assert_eq!(first.commit, "old");
    assert_eq!(merged.clone().after(&first).commit, "old");
    assert_eq!(merged.after(&at("old", NotQueued)).commit, "new");
}
