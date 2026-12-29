//! What is decided about other tasks, without Git. Whole runs are in
//! `scheduler/follow/tests/solve/another_task.rs`. They protect
//! `docs/task-model.md#a-task-whose-pull-request-merges-by-itself`.

use super::event::samples::sample_taken_in;
use super::*;
use crate::earlier::event::samples::{sample_base_conflict, sample_conflict, sample_task_conflict};
use crate::event::PullRequest;
use crate::pull_request::event::samples::{sample_pull_request, sample_status, sample_unreachable};
use crate::task::samples;

fn id(id: u64) -> TaskId {
    TaskId::new(id).unwrap()
}

/// What GitHub says about a pull request with the commit `c2` that it is about to merge.
fn status() -> PullRequestStatus {
    PullRequestStatus {
        commit: "c2".to_owned(),
        is_draft: false,
        ..sample_status()
    }
}

/// The task `number`, which passed with the commit `c2` and has pull request 40 with that.
fn merging(number: u64) -> Task {
    Task {
        id: id(number),
        commit: Some("c2".to_owned()),
        pull_request: Some(PullRequest {
            commit: "c2".to_owned(),
            ..sample_pull_request()
        }),
        pull_request_status: Some(status()),
        ..samples::task(TaskState::Passed)
    }
}

/// Task 2 in `state`, which took in task 1 and has solved that.
fn later(state: TaskState) -> Task {
    let mut task = Task {
        id: id(2),
        commit: Some("mine".to_owned()),
        ..samples::task(state)
    };
    task.note_taken_in(&sample_taken_in());
    task.earlier[0].had = Some("c2".to_owned());
    task
}

fn by_id(tasks: impl IntoIterator<Item = Task>) -> BTreeMap<TaskId, Task> {
    { tasks.into_iter() }.map(|task| (task.id, task)).collect()
}

#[test]
fn only_what_github_is_about_to_merge_as_it_passed_is_taken_in() {
    let expected = Merging {
        task: id(1),
        pull_request: 40,
        commit: "c2".to_owned(),
    };
    assert_eq!(Merging::of(&merging(1), "main"), Some(expected));
    assert_eq!(Merging::of(&merging(1), "release"), None);

    let on_github = |status| Task {
        pull_request_status: status,
        ..merging(1)
    };
    let in_state = |state| Task {
        state,
        ..merging(1)
    };
    let auto_merge = |auto_merge| {
        on_github(Some(PullRequestStatus {
            auto_merge,
            ..status()
        }))
    };
    let is = |state| on_github(Some(PullRequestStatus { state, ..status() }));
    for (why, task) in vec![
        ("GitHub was not asked", on_github(None)),
        ("it did not say", auto_merge(None)),
        ("auto-merge is off", auto_merge(Some(false))),
        ("merged", is(PullRequestState::Merged)),
        ("closed", is(PullRequestState::Closed)),
        (
            "GitHub merges no draft",
            on_github(Some(PullRequestStatus {
                is_draft: true,
                ..status()
            })),
        ),
        (
            "somebody else pushed to it",
            on_github(Some(PullRequestStatus {
                commit: "theirs".to_owned(),
                ..status()
            })),
        ),
        (
            "GitHub does not answer anymore",
            Task {
                pull_request_unreachable: Some(sample_unreachable()),
                ..merging(1)
            },
        ),
        (
            "it was not pushed since",
            Task {
                pull_request: Some(sample_pull_request()),
                ..merging(1)
            },
        ),
        (
            "it has another commit",
            Task {
                commit: Some("c3".to_owned()),
                ..merging(1)
            },
        ),
        (
            "a person made it",
            Task {
                pull_request: None,
                ..merging(1)
            },
        ),
        ("its agent works again", in_state(TaskState::Running)),
        ("a person looks at it", in_state(TaskState::NeedsReview)),
        ("dropped", in_state(TaskState::Dropped)),
    ] {
        assert_eq!(Merging::of(&task, "main"), None, "{why}");
    }
}

#[test]
fn the_others_come_by_their_numbers_without_those_that_the_task_has() {
    let own = Task {
        after: vec![id(4)],
        ..Task {
            id: id(3),
            ..samples::task(TaskState::Verifying)
        }
    };
    let quiet = Task {
        pull_request_status: None,
        ..merging(5)
    };
    // Its branch has the changes of task 3, although it does not need that one anymore. So it waits
    // for the merge of task 3 all the same.
    let mut waits = merging(7);
    waits.earlier = vec![Earlier {
        task: id(3),
        had: Some("c3".to_owned()),
        now: Some("c3".to_owned()),
        closed: None,
    }];
    let tasks = by_id([merging(6), merging(4), merging(2), own, quiet, waits]);
    let found = Merging::others(&tasks, id(3), "main");
    let found: Vec<_> = found.iter().map(|it| it.task.get()).collect();
    assert_eq!(found, [2, 6]);
}

#[test]
fn a_task_with_an_open_pull_request_or_a_conflict_takes_none_in() {
    let own = || samples::task(TaskState::Verifying);
    let pushed = |state: Option<PullRequestState>| Task {
        pull_request: Some(sample_pull_request()),
        pull_request_status: state.map(|state| PullRequestStatus { state, ..status() }),
        ..own()
    };
    let conflicts = Task {
        update_conflict: Some(Box::new(sample_base_conflict())),
        ..own()
    };
    for (why, task, may) in [
        ("it has none", own(), true),
        ("closed", pushed(Some(PullRequestState::Closed)), true),
        ("open", pushed(Some(PullRequestState::Open)), false),
        ("merged", pushed(Some(PullRequestState::Merged)), false),
        ("nobody knows", pushed(None), false),
        ("it has a conflict", conflicts, false),
    ] {
        assert_eq!(task.may_take_in(), may, "{why}");
    }
}

/// #644, "If the other one is dropped, cleaned, or closed without a merge, or gets new commits, or its
/// auto-merge is turned off, the task shows that"
#[test]
fn the_task_says_in_which_way_the_other_one_changed_its_mind() {
    let in_state = |state| Task {
        state,
        ..merging(1)
    };
    let is = |change: fn(&mut PullRequestStatus)| {
        let mut task = merging(1);
        change(task.pull_request_status.as_mut().unwrap());
        task
    };
    let newer = Task {
        commit: Some("c3".to_owned()),
        ..merging(1)
    };
    // Nook has pushed again, and GitHub still names the commit of before.
    let mut pushed_again = merging(1);
    pushed_again.pull_request.as_mut().unwrap().commit = "c3".to_owned();
    let unknown = Task {
        pull_request_status: None,
        ..merging(1)
    };
    // Nobody asks GitHub again about a pull request that is merged.
    let mut merged_since = is(|it| it.auto_merge = Some(false));
    merged_since.state = TaskState::Merged;
    let waits = "it waits for the merge of task 1";
    for (other, turned, says) in vec![
        (merged_since, None, None),
        (merging(1), None, None),
        (unknown, None, None),
        (is(|it| it.auto_merge = None), None, None),
        (pushed_again, None, None),
        (in_state(TaskState::Merged), None, None),
        (is(|it| it.state = PullRequestState::Merged), None, None),
        (
            in_state(TaskState::Dropped),
            Some(Turned::Dropped),
            Some("dropped"),
        ),
        (
            in_state(TaskState::Cleaned),
            Some(Turned::Cleaned),
            Some("cleaned"),
        ),
        (
            is(|it| it.state = PullRequestState::Closed),
            Some(Turned::Closed),
            Some("its pull request was closed without a merge"),
        ),
        (
            is(|it| it.commit = "theirs".to_owned()),
            Some(Turned::NewCommits),
            Some("its pull request has other commits"),
        ),
        (
            is(|it| it.auto_merge = Some(false)),
            Some(Turned::AutoMergeOff),
            Some("its pull request does not merge by itself anymore"),
        ),
    ] {
        let mut tasks = by_id([other, later(TaskState::NeedsReview)]);
        crate::earlier::look(&mut tasks);
        look(&mut tasks);
        let task = &tasks[&id(2)];
        assert_eq!(task.turned(id(1)), turned, "{says:?}");
        assert_eq!(task.turned(id(3)), None);
        // It has to be seen although the task is not Passed.
        let expected = says.map(|says| format!("{waits} ({says})"));
        assert_eq!(task.about_earlier(), expected);
    }

    // Another commit of the task itself says how both differ.
    let mut tasks = by_id([newer, later(TaskState::NeedsReview)]);
    crate::earlier::look(&mut tasks);
    look(&mut tasks);
    let task = &tasks[&id(2)];
    assert_eq!(task.turned(id(1)), Some(Turned::NewCommits));
    let says = "task 1 has commit c3 now, and this one has its commit c2";
    assert_eq!(task.about_earlier().as_deref(), Some(says));

    // An update has brought it in since.
    tasks.get_mut(&id(2)).unwrap().earlier[0].had = Some("c3".to_owned());
    let other = tasks.get_mut(&id(1)).unwrap();
    other.pull_request.as_mut().unwrap().commit = "c3".to_owned();
    other.pull_request_status.as_mut().unwrap().commit = "c3".to_owned();
    look(&mut tasks);
    assert_eq!(tasks[&id(2)].turned(id(1)), None);
}

#[test]
fn a_task_that_is_taken_in_is_one_that_comes_before() {
    let task = later(TaskState::Verifying);
    assert_eq!(task.after, [id(1)]);
    assert_eq!(task.needs(), [id(1)]);
    let earlier = &task.earlier[0];
    assert_eq!(
        (earlier.task, &earlier.now),
        (id(1), &Some("c2".to_owned()))
    );
}

#[test]
fn a_conflict_with_it_is_shown_until_that_is_merged() {
    let shown = |task: &Task, other: Task| {
        let tasks = by_id([other, task.clone()]);
        shown(task, &tasks, "main").next()
    };
    let conflicts = |state, files: usize| {
        let mut conflict = sample_task_conflict();
        conflict.files = (0..files).map(|it| it.to_string()).collect();
        Task {
            update_conflict: Some(Box::new(conflict)),
            ..later(state)
        }
    };
    let found = shown(&later(TaskState::NeedsReview), merging(1)).unwrap();
    assert_eq!((found.comes, found.turned), (Comes::TakenIn, None));
    assert_eq!(
        (&*found.base, &*found.files),
        ("main", &["src/lib.rs".to_owned()][..])
    );
    let other = found.task.unwrap();
    assert_eq!((other.id, other.merges_by_itself), (id(1), true));

    let solving = Task {
        previous_state: Some(TaskState::Verifying),
        ..conflicts(TaskState::Running, 1)
    };
    for (task, comes) in [
        (solving, Comes::BeingSolved),
        (conflicts(TaskState::NeedsReview, 1), Comes::Now),
        (conflicts(TaskState::Verifying, 1), Comes::AfterAnotherRun),
    ] {
        let found = shown(&task, merging(1)).unwrap();
        assert_eq!((found.comes, found.files), (comes, vec!["0".to_owned()]));
    }
    let many = shown(&conflicts(TaskState::NeedsReview, 12), merging(1)).unwrap();
    assert_eq!((many.files.len(), many.more_files), (10, 2));
    let mut lacks = later(TaskState::Passed);
    lacks.taken_in[0].is_missing = true;
    let found = shown(&lacks, merging(1)).unwrap();
    assert_eq!(found.comes, Comes::AfterAMerge);
    // The approval said that it is right with this commit, and not that it has it.
    let now = lacks.earlier[0].now.clone();
    lacks.earlier[0].had = now;
    assert_eq!(lacks.built_on("c0ffee").of[0].commit, None);
    lacks.taken_in[0].is_missing = false;
    assert!(lacks.built_on("c0ffee").of[0].commit.is_some());
    // A conflict with something else says nothing about it.
    for other in [sample_base_conflict(), sample_conflict()] {
        let task = Task {
            update_conflict: Some(Box::new(other)),
            ..later(TaskState::NeedsReview)
        };
        assert_eq!(shown(&task, merging(1)).unwrap().comes, Comes::TakenIn);
    }

    let mut merged = merging(1);
    merged.pull_request_status.as_mut().unwrap().state = PullRequestState::Merged;
    assert_eq!(shown(&later(TaskState::NeedsReview), merged), None);
    let closed = Task {
        state: TaskState::Merged,
        ..merging(1)
    };
    assert_eq!(shown(&later(TaskState::NeedsReview), closed), None);
}

/// Otherwise the task would say that the other one has changed, and offer an update that is refused.
#[test]
fn a_task_that_is_being_taken_in_does_not_count_as_changed() {
    let mut task = later(TaskState::NeedsReview);
    task.earlier[0].had = None;
    assert!(task.is_behind());
    task.update_conflict = Some(Box::new(sample_task_conflict()));
    assert!(!task.is_behind());
    assert!(!task.may_need_update());
    let says = "the last changes of task 1 conflict in src/lib.rs";
    assert_eq!(task.about_earlier().as_deref(), Some(says));
}
