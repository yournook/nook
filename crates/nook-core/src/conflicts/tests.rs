//! What is compared and what is claimed, without Git. `look/tests.rs` has what needs Git.

use std::time::{Duration, UNIX_EPOCH};

use super::*;
use crate::dependency::{Blocker, BlockerStatus};
use crate::earlier::Earlier;
use crate::earlier::event::samples::{sample_base_conflict, sample_conflict, sample_task_conflict};
use crate::event::PullRequest;
use crate::issue::event::samples::sample_blockers;
use crate::pull_request::event::samples::{sample_pull_request, sample_status};
use crate::pull_request::{Mergeability, PullRequestStatus};
use crate::taken_in::event::TaskTakenIn;
use crate::taken_in::event::samples::sample_taken_in;
use crate::task::samples;

fn id(id: u64) -> TaskId {
    TaskId::new(id).unwrap()
}

/// The task `number` in `state`, with the commit `c<number>` unless its agent has not ended yet.
fn task(number: u64, state: TaskState) -> Task {
    let ends = !matches!(state, TaskState::Preparing | TaskState::Running);
    Task {
        id: id(number),
        given_title: Some(format!("Task {number}").parse().unwrap()),
        commit: ends.then(|| format!("c{number}")),
        is_uncommitted: state == TaskState::Running,
        ..samples::task(state)
    }
}

fn by_id(tasks: impl IntoIterator<Item = Task>) -> BTreeMap<TaskId, Task> {
    { tasks.into_iter() }.map(|task| (task.id, task)).collect()
}

fn looked(number: u64, commit: Option<&str>) -> LookedTask {
    LookedTask {
        task: id(number),
        commit: commit.map(str::to_owned),
    }
}

fn conflict(number: u64, with: Option<u64>) -> Conflict {
    Conflict::new((id(number), with.map(id)), &["a".to_owned()]).unwrap()
}

/// What a look has found that compared the tasks 1 to 3 as [`task`] makes them, of which 1 works.
fn found(conflicts: Vec<Conflict>) -> FoundConflicts {
    FoundConflicts {
        looked_at: Some(UNIX_EPOCH),
        base: "main".to_owned(),
        tasks: vec![
            looked(1, None),
            looked(2, Some("c2")),
            looked(3, Some("c3")),
        ],
        conflicts,
        not_known: Vec::new(),
    }
}

fn three() -> BTreeMap<TaskId, Task> {
    by_id([
        task(1, TaskState::Running),
        task(2, TaskState::NeedsReview),
        task(3, TaskState::Verifying),
    ])
}

fn hint(found: &FoundConflicts, number: u64, tasks: &BTreeMap<TaskId, Task>) -> Option<String> {
    found.of(id(number), tasks)?.hint()
}

fn why(found: &FoundConflicts, number: u64, tasks: &BTreeMap<TaskId, Task>) -> Option<String> {
    found.of(id(number), tasks).unwrap().not_known
}

/// #644, "Which pairs"
#[test]
fn the_changes_of_a_task_are_its_files_its_commit_or_what_was_pushed() {
    let without_commit = |state| Task {
        commit: None,
        ..task(1, state)
    };
    // Its agent was stopped or has failed, in its first run or a later one.
    let left = |state| Task {
        is_uncommitted: true,
        ..task(1, state)
    };
    // A fix is not pushed yet.
    let pushed = Task {
        pull_request: Some(sample_pull_request()),
        ..task(1, TaskState::Passed)
    };
    let merged = Task {
        pull_request_status: Some(PullRequestStatus {
            state: PullRequestState::Merged,
            ..sample_status()
        }),
        ..pushed.clone()
    };
    let open = Task {
        pull_request_status: Some(sample_status()),
        ..pushed.clone()
    };
    let taken_back = Task {
        commit: None,
        ..open.clone()
    };
    let works_again = Task {
        state: TaskState::Running,
        is_uncommitted: true,
        ..merged.clone()
    };
    for (task, expected) in vec![
        (without_commit(TaskState::Queued), Changes::Nothing),
        (without_commit(TaskState::Waiting), Changes::Nothing),
        (without_commit(TaskState::Preparing), Changes::Nothing),
        (without_commit(TaskState::Passed), Changes::Nothing),
        (task(1, TaskState::Running), Changes::InWorktree),
        (works_again, Changes::InWorktree),
        (task(1, TaskState::Verifying), Changes::In("c1")),
        (task(1, TaskState::NeedsReview), Changes::In("c1")),
        (task(1, TaskState::Passed), Changes::In("c1")),
        (task(1, TaskState::Failed), Changes::In("c1")),
        (task(1, TaskState::Error), Changes::In("c1")),
        (left(TaskState::Error), Changes::InWorktree),
        (left(TaskState::Queued), Changes::InWorktree),
        (left(TaskState::Dropped), Changes::Nothing),
        (pushed, Changes::In("c1")),
        (open, Changes::In("c1")),
        (taken_back, Changes::In("c0ffee")),
        (merged, Changes::Nothing),
        (task(1, TaskState::Merged), Changes::Nothing),
        (task(1, TaskState::Dropped), Changes::Nothing),
        (task(1, TaskState::Cleaned), Changes::Nothing),
    ] {
        assert_eq!(Changes::of(&task), expected, "{:?}", task.state);
    }
}

/// #644, "A task and one that it comes after are no pair"
#[test]
fn each_two_tasks_are_compared_unless_one_comes_after_the_other() {
    let after = |number, needs: u64| Task {
        after: vec![id(needs)],
        ..task(number, TaskState::NeedsReview)
    };
    let free = |number| task(number, TaskState::NeedsReview);
    let with_base = [(id(1), None), (id(2), None), (id(3), None)];
    let all = [(1, 2), (1, 3), (2, 3)];

    let blocked = Task {
        blocked_by: vec![Blocker {
            status: BlockerStatus::Task { task: id(1) },
            ..sample_blockers().remove(0)
        }],
        ..free(2)
    };
    let built_on = Task {
        earlier: vec![Earlier {
            task: id(1),
            had: None,
            now: None,
            closed: None,
        }],
        ..free(2)
    };
    for (tasks, expected) in [
        (vec![free(1), free(2), free(3)], &all[..]),
        // A third one conflicts with both.
        (vec![free(1), after(2, 1), free(3)], &[(1, 3), (2, 3)]),
        (vec![after(1, 2), free(2), free(3)], &[(1, 3), (2, 3)]),
        (vec![free(1), blocked, free(3)], &[(1, 3), (2, 3)]),
        (vec![free(1), built_on, free(3)], &[(1, 3), (2, 3)]),
        // Through another one.
        (vec![free(1), after(2, 1), after(3, 2)], &[]),
        // One that nobody knows any more changes nothing.
        (vec![after(1, 9), free(2), free(3)], &all),
    ] {
        let expected = expected
            .iter()
            .map(|&(one, other)| (id(one), Some(id(other))));
        let expected: Vec<_> = with_base.into_iter().chain(expected).collect();
        assert_eq!(pairs(&by_id(tasks), &[1, 2, 3].map(id)), expected);
    }
    // Only those that have something.
    let tasks = by_id([free(1), free(2), free(3)]);
    let expected = [(id(1), None), (id(3), None), (id(1), Some(id(3)))];
    assert_eq!(pairs(&tasks, &[1, 3].map(id)), expected);
}

/// docs/terminal-ui/conflicts.md, "Nook begins with it the next time"
#[test]
fn the_pair_whose_turn_is_the_longest_ago_comes_first() {
    let [a, b, c] = [1, 2, 3].map(|number| (id(number), None));
    let all = vec![a, b, c];
    let first = Turns::default();
    assert_eq!(first.in_order(all.clone()), all);
    // The time is over after the first two.
    let mut second = first.next(&all);
    second.had(a);
    second.had(b);
    assert_eq!(second.in_order(all.clone()), [c, a, b]);
    let mut third = second.next(&all);
    third.had(c);
    third.had(a);
    assert_eq!(third.in_order(all.clone()), [b, a, c]);
    // One that is new has had none, and neither has one that comes back.
    let last = third.next(&[a, c]);
    assert_eq!(last.in_order(all), [b, a, c]);
    assert_eq!(last.last.len(), 2);
}

/// #644, "When"
#[test]
fn nook_looks_again_only_if_something_may_have_changed() {
    let at = |seconds| Some(UNIX_EPOCH + Duration::from_secs(seconds));
    let works = |run, operation| Signs::from([(id(1), Sign::Works(run, operation))]);
    let rests = |commit: &str| Signs::from([(id(1), Sign::Rests(commit.to_owned()))]);
    let left = |run, operation| Signs::from([(id(1), Sign::Left(run, operation))]);
    // An agent that works, and one that has left something that can still write.
    let two = |left| {
        let works = Sign::Works(1, at(1));
        Signs::from([(id(1), works), (id(2), Sign::Left(1, left))])
    };
    for (last, now, on_round, on_end) in [
        (None, works(1, at(1)), true, true),
        (Some(works(1, at(1))), works(1, at(1)), false, false),
        (Some(works(1, at(1))), works(1, at(2)), true, true),
        (Some(works(1, at(1))), works(2, at(1)), true, true),
        // It tells of nothing, so it can have changed anything.
        (Some(works(1, None)), works(1, None), true, true),
        // Nobody works.
        (None, rests("a"), false, true),
        (Some(rests("a")), rests("b"), false, true),
        (Some(rests("a")), rests("a"), false, false),
        (Some(works(1, at(1))), rests("a"), false, true),
        // It was stopped.
        (Some(works(1, at(1))), left(1, at(1)), false, true),
        (Some(left(1, at(1))), left(1, at(1)), false, false),
        (Some(left(1, at(1))), left(2, at(1)), false, true),
        (Some(two(at(1))), two(at(1)), false, false),
        (Some(two(None)), two(None), true, true),
        (None, Signs::new(), false, true),
    ] {
        let found = [false, true].map(|is_end| is_due(last.as_ref(), &now, is_end));
        assert_eq!(found, [on_round, on_end], "{last:?} {now:?}");
    }
}

#[test]
fn a_sign_is_the_last_operation_of_an_agent_or_the_commit_of_a_task() {
    let working = Task {
        run_event: 7,
        ..task(1, TaskState::Running)
    };
    let queued = Task {
        commit: None,
        ..task(3, TaskState::Queued)
    };
    let stopped = Task {
        run_event: 8,
        is_uncommitted: true,
        ..task(4, TaskState::Error)
    };
    let tasks = by_id([working, task(2, TaskState::Passed), queued, stopped]);
    let at = |task: TaskId| UNIX_EPOCH + Duration::from_secs(u64::from(task == id(4)));
    let signs = signs(&tasks, |task| Some(at(task.id)));
    let expected = [
        (id(1), Sign::Works(7, Some(at(id(1))))),
        (id(2), Sign::Rests("c2".to_owned())),
        (id(4), Sign::Left(8, Some(at(id(4))))),
    ];
    assert_eq!(signs, expected.into());
}

#[test]
fn a_conflict_names_the_first_files_and_counts_the_others() {
    let files: Vec<_> = (0..12).map(|number| number.to_string()).collect();
    let pair = (id(1), None);
    assert_eq!(Conflict::new(pair, &[]), None);
    for (count, more_files) in [(1, 0), (10, 0), (11, 1), (12, 2)] {
        let found = Conflict::new(pair, &files[..count]).unwrap();
        assert_eq!(found.files, files[..count.min(10)]);
        assert_eq!(found.more_files, more_files);
    }
}

/// #644, "Both tasks of a pair show it"
#[test]
fn both_tasks_of_a_pair_have_the_conflict_with_the_other_one_as_it_is_now() {
    let mut tasks = three();
    tasks.get_mut(&id(3)).unwrap().pull_request = Some(PullRequest {
        commit: "c3".to_owned(),
        ..sample_pull_request()
    });
    let found = found(vec![
        conflict(1, Some(3)),
        conflict(1, Some(2)),
        conflict(1, None),
    ]);
    let other = |number, state, pull_request| ConflictWith {
        base: "main".to_owned(),
        task: Some(OtherTask {
            id: id(number),
            title: format!("Task {number}"),
            state,
            pull_request,
            merges_by_itself: false,
        }),
        files: vec!["a".to_owned()],
        more_files: 0,
        comes: Comes::AfterAMerge,
        turned: None,
    };
    let base = ConflictWith {
        task: None,
        comes: Comes::AfterTheAgent,
        ..other(1, TaskState::Running, None)
    };
    let review = other(2, TaskState::NeedsReview, None);
    let verifying = other(3, TaskState::Verifying, Some(40));
    let expected = TaskConflicts {
        looked_at: Some(UNIX_EPOCH),
        not_known: None,
        with: vec![base, review, verifying],
    };
    assert_eq!(found.of(id(1), &tasks), Some(expected));
    for number in [2, 3] {
        let known = found.of(id(number), &tasks).unwrap();
        assert_eq!(known.with, [other(1, TaskState::Running, None)]);
        assert_eq!(known.not_known, None);
    }
    assert_eq!(found.of(id(9), &tasks), None);
    assert_eq!(found.of_all(&tasks).len(), 3);
}

/// The card has no conflict that is solved, and says in its own words that the agent solves one.
#[test]
fn the_hint_has_only_the_tasks_with_which_a_conflict_is_still_to_come() {
    let mut tasks = three();
    tasks.get_mut(&id(2)).unwrap().note_taken_in(&TaskTakenIn {
        task: id(3),
        ..sample_taken_in()
    });
    let found = found(vec![conflict(1, Some(2))]);
    let known = found.of(id(2), &tasks).unwrap();
    let comes = known.with.iter().map(|with| with.comes);
    let expected = [Comes::AfterAMerge, Comes::TakenIn];
    assert_eq!(comes.collect::<Vec<_>>(), expected);
    assert_eq!(known.hint().unwrap(), "conflicts with 1");
}

/// #644, "it goes away in both as soon as ... one of the two is merged, dropped, or cleaned"
#[test]
fn a_conflict_is_over_once_one_of_the_two_is_closed() {
    let found = found(vec![conflict(1, Some(2)), conflict(2, Some(3))]);
    for state in [TaskState::Merged, TaskState::Dropped, TaskState::Cleaned] {
        let mut tasks = three();
        tasks.get_mut(&id(2)).unwrap().state = state;
        assert_eq!(found.of(id(2), &tasks), None);
        for number in [1, 3] {
            let known = found.of(id(number), &tasks).unwrap();
            assert_eq!((known.with, known.not_known), (Vec::new(), None));
        }
    }
    // One can come after the other since.
    let mut tasks = three();
    tasks.get_mut(&id(3)).unwrap().after = vec![id(2)];
    assert_eq!(hint(&found, 3, &tasks), None);
}

/// #644, "Not known is never 'no conflict'"
#[test]
fn nothing_is_claimed_of_changes_that_nobody_has_looked_at() {
    let found = found(vec![conflict(1, Some(2)), conflict(2, Some(3))]);
    let mut tasks = three();
    tasks.get_mut(&id(2)).unwrap().commit = Some("new".to_owned());
    for number in [1, 2, 3] {
        assert_eq!(hint(&found, number, &tasks), None);
    }
    let own = "Nook has not looked at its last changes yet";
    let other = "Nook has not looked at the last changes of task 2 yet";
    assert_eq!(why(&found, 2, &tasks).as_deref(), Some(own));
    assert_eq!(why(&found, 1, &tasks).as_deref(), Some(other));

    // The commit of an agent that has just ended is what it had in its worktree.
    let mut tasks = three();
    tasks.insert(id(1), task(1, TaskState::Verifying));
    assert_eq!(hint(&found, 1, &tasks).unwrap(), "conflicts with 2");
    // One that began to work again still has the commit that was compared.
    let mut tasks = three();
    tasks.insert(id(2), task(2, TaskState::Running));
    assert_eq!(hint(&found, 1, &tasks).unwrap(), "conflicts with 2");
    // Not if it has got another one before that.
    tasks.get_mut(&id(2)).unwrap().commit = Some("new".to_owned());
    assert_eq!(hint(&found, 1, &tasks), None);
    assert_eq!(why(&found, 1, &tasks).as_deref(), Some(other));

    // A new agent has changed nothing yet, but one that was stopped and a new commit have.
    let mut tasks = three();
    tasks.insert(id(4), task(4, TaskState::Running));
    assert_eq!(why(&found, 1, &tasks), None);
    assert_eq!(why(&found, 4, &tasks).as_deref(), Some(own));
    tasks.insert(id(4), task(4, TaskState::Verifying));
    assert!(why(&found, 1, &tasks).unwrap().contains("task 4"));
    let stopped = Task {
        is_uncommitted: true,
        commit: None,
        ..task(4, TaskState::Error)
    };
    tasks.insert(id(4), stopped);
    assert!(why(&found, 1, &tasks).unwrap().contains("task 4"));
    // One that comes after it has its changes, whatever they are.
    tasks.get_mut(&id(1)).unwrap().after = vec![id(4)];
    assert_eq!(why(&found, 1, &tasks), None);

    let never = FoundConflicts::default();
    let expected = "Nook has not looked since its daemon started";
    assert_eq!(why(&never, 1, &three()).as_deref(), Some(expected));
}

#[test]
fn what_failed_is_said_to_those_whom_it_is_about() {
    let with = |about| FoundConflicts {
        not_known: vec![NotKnown {
            about,
            why: "broken".to_owned(),
        }],
        ..found(vec![conflict(2, Some(3))])
    };
    let own = Some("broken");
    let of = |other| Some(["", "task 1: broken", "task 2: broken"][other]);
    for (about, expected) in [
        (About::Project, [own, own, own]),
        (About::Task(id(1)), [own, of(1), of(1)]),
        (About::Base(id(1)), [own, None, None]),
        (About::Tasks(id(1), id(2)), [of(2), of(1), None]),
        // It is closed or gone since.
        (About::Task(id(9)), [None, None, None]),
    ] {
        let found = with(about);
        let said = [1, 2, 3].map(|number| why(&found, number, &three()));
        assert_eq!(said.each_ref().map(Option::as_deref), expected, "{about:?}");
        // What was found holds all the same.
        assert_eq!(hint(&found, 3, &three()).unwrap(), "conflicts with 2");
    }
    let failed = FoundConflicts::failed(UNIX_EPOCH, "broken".to_owned());
    assert_eq!(failed.looked_at, Some(UNIX_EPOCH));
    assert_eq!(why(&failed, 1, &three()).as_deref(), own);
}

#[test]
fn the_conflict_with_the_base_branch_comes_when_something_takes_that_in() {
    let conflicting = |state| Task {
        update_conflict: Some(Box::new(sample_base_conflict())),
        ..task(1, state)
    };
    // The agent runs, and the task came to that from this state.
    let after = |state| Task {
        previous_state: Some(state),
        ..conflicting(TaskState::Running)
    };
    let on_github = |mergeability| Task {
        commit: Some("c0ffee".to_owned()),
        pull_request: Some(sample_pull_request()),
        pull_request_status: Some(PullRequestStatus {
            mergeability,
            checks: Vec::new(),
            reviews: Vec::new(),
            ..sample_status()
        }),
        ..task(1, TaskState::Passed)
    };
    let with_earlier = Task {
        update_conflict: Some(Box::new(sample_conflict())),
        ..task(1, TaskState::NeedsReview)
    };
    for (task, expected) in vec![
        (task(1, TaskState::Preparing), Comes::AfterTheAgent),
        (task(1, TaskState::Running), Comes::AfterTheAgent),
        (conflicting(TaskState::Running), Comes::AfterTheAgent),
        (after(TaskState::Preparing), Comes::AfterTheAgent),
        (after(TaskState::Verifying), Comes::BeingSolved),
        // It has solved it, and what conflicts now is something else.
        (
            Task {
                update_conflict: None,
                ..after(TaskState::Verifying)
            },
            Comes::AfterTheAgent,
        ),
        // An update by a person is in conflict with an earlier task, and not with this branch.
        (
            Task {
                update_conflict: Some(Box::new(sample_conflict())),
                ..after(TaskState::Verifying)
            },
            Comes::AfterTheAgent,
        ),
        // The agent solves the conflict with another task, and that says nothing about this branch.
        (
            Task {
                update_conflict: Some(Box::new(sample_task_conflict())),
                ..after(TaskState::Verifying)
            },
            Comes::AfterTheAgent,
        ),
        (
            Task {
                update_conflict: Some(Box::new(sample_task_conflict())),
                ..task(1, TaskState::NeedsReview)
            },
            Comes::AfterAnotherRun,
        ),
        (task(1, TaskState::Verifying), Comes::AfterAnotherRun),
        (task(1, TaskState::NeedsReview), Comes::AfterAnotherRun),
        // It can be fixed, but that would not solve this conflict.
        (task(1, TaskState::Failed), Comes::AfterAnotherRun),
        (with_earlier, Comes::AfterAnotherRun),
        (conflicting(TaskState::NeedsReview), Comes::Now),
        (conflicting(TaskState::Verifying), Comes::AfterAnotherRun),
        (on_github(sample_status().mergeability), Comes::Now),
        (on_github(Mergeability::Clean), Comes::AfterAnotherRun),
    ] {
        assert_eq!(comes_from_base(&task), expected, "{:?}", task.state);
    }
}

/// docs/terminal-ui/conflicts.md
#[test]
fn the_hint_names_up_to_two_tasks() {
    let with = |numbers: &[u64], base: bool| {
        let mut tasks = by_id([task(1, TaskState::Running)]);
        let mut found = found(numbers.iter().map(|&it| conflict(1, Some(it))).collect());
        found.conflicts.extend(base.then(|| conflict(1, None)));
        for &number in numbers {
            tasks.insert(id(number), task(number, TaskState::Passed));
            found
                .tasks
                .push(looked(number, Some(&format!("c{number}"))));
        }
        hint(&found, 1, &tasks)
    };
    for (numbers, base, expected) in [
        (&[][..], false, None),
        (&[], true, Some("conflicts with main")),
        (&[23], false, Some("conflicts with 23")),
        (&[23, 25], false, Some("conflicts with 23 and 25")),
        (&[23, 25, 26], false, Some("conflicts with 3 tasks")),
        (&[23], true, Some("conflicts with main and 23")),
        (&[23, 25], true, Some("conflicts with main, 23 and 25")),
        (&[23, 25, 26], true, Some("conflicts with main and 3 tasks")),
    ] {
        assert_eq!(with(numbers, base).as_deref(), expected);
    }
}
