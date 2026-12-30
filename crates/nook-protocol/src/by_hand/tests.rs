use std::time::UNIX_EPOCH;

use super::samples::{sample_by_hand, sample_line};
use super::{ByHand, CommitBy, NewCommit, WorktreeNow};
use crate::event::{BranchLeft, CommitsFound, Event, RecordedEvent, StateChanged};
use crate::task::samples::task;
use crate::task::{Task, TaskState};
use crate::transition::Trigger;

use CommitBy::{Agent, Person, Unknown};

fn commit(hash: &str, by: CommitBy) -> NewCommit {
    let line = sample_line(hash, "Correct it");
    NewCommit { line, by }
}

/// Only new commits, by these.
fn new(by: &[CommitBy]) -> ByHand {
    ByHand {
        commits: by.iter().map(|&by| commit("c1", by)).collect(),
        count: by.len(),
        from_base: false,
        lost: Vec::new(),
        ..sample_by_hand()
    }
}

#[test]
fn what_there_is_is_described_and_needs_a_yes_unless_all_of_it_is_by_a_person() {
    for (by, said, needs_a_yes) in [
        (&[Person][..], "1 commit by you", false),
        (&[Person, Person], "2 commits by you", false),
        (&[Agent], "1 commit by the agent", true),
        (&[Agent, Agent], "2 commits by the agent", true),
        (&[Unknown], "1 newer commit", true),
        (&[Agent, Person], "2 newer commits", true),
    ] {
        let found = new(by);
        assert_eq!(
            (&*found.describe(), found.needs_a_yes()),
            (said, needs_a_yes)
        );
        assert!(!found.is_rewritten());
    }
    // Not all of them are named, so nobody knows about the others.
    let many = ByHand {
        count: 300,
        ..new(&[Person])
    };
    assert_eq!(many.describe(), "300 newer commits");
    assert!(many.needs_a_yes());
    let lost = vec![sample_line("c0ffee", "Add it")];
    for (by, said) in [
        (&[][..], "the branch was moved back"),
        (&[Person], "the branch was rewritten"),
    ] {
        let lost = lost.clone();
        let found = ByHand { lost, ..new(by) };
        assert_eq!(found.describe(), said);
        assert!(found.is_rewritten() && found.needs_a_yes());
    }
}

#[test]
fn commits_of_the_base_branch_are_described_without_a_maker() {
    let from_base = |found| ByHand {
        from_base: true,
        ..found
    };
    let only = from_base(new(&[]));
    assert_eq!(only.describe(), "newer commits of the base branch");
    assert!(only.needs_a_yes() && !only.is_rewritten());
    let with_a_commit = from_base(new(&[Person]));
    assert_eq!(with_a_commit.describe(), "1 commit by you");
    let rebased = ByHand {
        lost: vec![sample_line("c0ffee", "Add it")],
        ..only
    };
    assert_eq!(rebased.describe(), "the branch was rewritten");
}

#[test]
fn why_a_pull_request_is_not_merged_names_what_it_lacks_and_what_to_do() {
    let lost = vec![sample_line("c0ffee", "Add it")];
    let moved_back = ByHand { lost, ..new(&[]) };
    for (found, said) in [
        (
            new(&[Person]),
            "the branch has 1 commit by you that is not in pull request #12; let the gates run on \
             it with c, or undo it",
        ),
        (
            new(&[Person, Unknown]),
            "the branch has 2 newer commits that are not in pull request #12; let the gates run on \
             them with c, or undo them",
        ),
        (
            moved_back,
            "the branch was moved back since pull request #12 was pushed; let the gates run on it \
             with c, or undo it",
        ),
    ] {
        assert_eq!(found.why_not_merged(12).as_deref(), Some(said));
    }
    let of_failed_run = ByHand {
        after_run: false,
        ..new(&[Agent])
    };
    assert_eq!(of_failed_run.why_not_merged(12), None);
}

#[test]
fn a_commit_and_its_maker_are_described_on_one_line() {
    let line = sample_line("1f3c5a7d9b", "Correct it");
    assert_eq!(line.describe(), "1f3c5a7 Correct it (Ada)");
    assert_eq!(sample_line("1f3", "x").describe(), "1f3 x (Ada)");
    let by = [Person, Agent, Unknown].map(CommitBy::describe);
    assert_eq!(by, ["by you", "by the agent", "Nook cannot tell by whom"]);
}

#[test]
fn files_that_are_not_committed_are_described_with_how_many_more_there_are() {
    let mut now = WorktreeNow::default();
    assert!(now.is_empty());
    assert_eq!(now.describe_uncommitted(), None);
    now.uncommitted = vec!["a".to_owned(), "b c".to_owned()];
    assert!(!now.is_empty());
    assert_eq!(now.describe_uncommitted().unwrap(), "a, b c");
    now.more = 1;
    assert_eq!(now.describe_uncommitted().unwrap(), "a, b c, and 1 more");
}

#[test]
fn only_a_task_that_has_ended_and_is_not_closed_takes_commits() {
    use strum::VariantArray as _;

    let takes = |state: &&TaskState| task(**state).takes_commits();
    let states: Vec<_> = TaskState::VARIANTS.iter().filter(takes).collect();
    let expected = [
        TaskState::NeedsReview,
        TaskState::Passed,
        TaskState::Failed,
        TaskState::Error,
    ];
    assert_eq!(states.len(), expected.len());
    assert!(expected.iter().all(|state| states.contains(&state)));
}

fn found_event(found: Option<ByHand>) -> Event {
    Event::CommitsFound(CommitsFound {
        by_hand: found.map(Box::new),
        kept: Vec::new(),
        without_base: false,
    })
}

#[test]
fn the_board_leaves_out_only_what_the_agent_committed_in_a_run_without_gates() {
    let lost = || vec![sample_line("c0ffee", "Add it")];
    for (by, after_run, lost, said) in [
        (&[Agent][..], false, Vec::new(), None),
        (&[Agent], true, Vec::new(), Some("1 commit by the agent")),
        (&[Person], false, Vec::new(), Some("1 commit by you")),
        (&[Unknown], false, Vec::new(), Some("1 newer commit")),
        (&[], false, lost(), Some("the branch was moved back")),
    ] {
        let found = ByHand {
            lost,
            after_run,
            ..new(by)
        };
        assert_eq!(found.note().as_deref(), said);
    }
}

#[test]
fn a_task_forgets_what_was_found_when_a_run_begins_or_ends() {
    let failed = task(TaskState::Failed);
    let after = |task: &Task, event| {
        let recorded = RecordedEvent {
            seq: 9,
            task: task.id,
            recorded_at: UNIX_EPOCH,
            event,
        };
        Task::after(Some(task.clone()), &recorded).unwrap()
    };
    let found = after(&failed, found_event(Some(sample_by_hand())));
    assert_eq!(found.by_hand, Some(Box::new(sample_by_hand())));
    let retry = StateChanged::new(TaskState::Failed, Trigger::Retry, "test".to_owned());
    // What a run that prepares goes on with is not there to be taken over.
    let prepares = after(
        &task(TaskState::Preparing),
        found_event(Some(sample_by_hand())),
    );
    assert_eq!(prepares.by_hand, None);
    let left = BranchLeft {
        commit: "c1".to_owned(),
        is_quiet: true,
    };
    for ends in [
        Event::StateChanged(retry.unwrap()),
        Event::BranchLeft(left),
        found_event(None),
    ] {
        assert_eq!(after(&found, ends).by_hand, None);
    }
}
