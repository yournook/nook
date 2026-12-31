use std::collections::BTreeMap;

use super::event::Taken;
use super::event::samples::{sample_base_conflict, sample_conflict};
use super::{Earlier, Links, look};
use crate::event::PushFailed;
use crate::pull_request::event::samples::{sample_pull_request, sample_status};
use crate::pull_request::{PullRequestState, PullRequestStatus};
use crate::task::samples::task;
use crate::task::{Task, TaskId, TaskState};

fn id(number: u64) -> TaskId {
    TaskId::new(number).unwrap()
}

fn earlier(number: u64, had: Option<&str>, now: Option<&str>) -> Earlier {
    Earlier {
        task: id(number),
        had: had.map(str::to_owned),
        now: now.map(str::to_owned),
        closed: None,
    }
}

/// The task `number`, which has not changed and was closed in this state, if it was.
fn closed(number: u64, closed: Option<TaskState>) -> Earlier {
    Earlier {
        closed,
        ..earlier(number, Some("c1"), Some("c1"))
    }
}

fn status(state: PullRequestState) -> PullRequestStatus {
    PullRequestStatus {
        state,
        ..sample_status()
    }
}

/// Task 2 in `state`, which has the changes of `earlier`.
fn later(state: TaskState, earlier: Vec<Earlier>) -> Task {
    Task {
        id: id(2),
        earlier,
        reason: "every check passed".to_owned(),
        ..task(state)
    }
}

#[test]
fn a_change_names_both_commits_short() {
    let said = |had, now| earlier(1, had, now).change();

    assert_eq!(
        said(Some("c1c1c1c1c1"), Some("c2")),
        "task 1 has commit c2 now, and this one has its commit c1c1c1c1"
    );
    assert_eq!(
        said(None, Some("c2c2c2c2c2")),
        "task 1 has commit c2c2c2c2 now, and this one has its no changes"
    );
}

#[test]
fn a_task_is_behind_only_while_an_earlier_one_has_another_commit() {
    let same = earlier(1, Some("c1"), Some("c1"));
    let none = earlier(3, None, None);
    let changed = earlier(4, Some("c4"), None);

    assert!(!later(TaskState::Passed, Vec::new()).is_behind());
    assert!(!later(TaskState::Passed, vec![same.clone(), none.clone()]).is_behind());
    let task = later(TaskState::Passed, vec![same, none, changed]);
    assert!(task.is_behind());
    let found: Vec<_> = task.changed_earlier().map(|it| it.task).collect();
    assert_eq!(found, [id(4)]);
    let conflicts = Task {
        update_conflict: Some(Box::new(sample_conflict())),
        ..later(TaskState::Passed, vec![earlier(1, Some("c1"), Some("c1"))])
    };
    assert!(conflicts.is_behind());
}

#[test]
fn a_task_needs_an_update_after_a_change_and_if_nook_could_not_make_one() {
    let failed = |in_update| Task {
        push_failed: Some(PushFailed {
            commit: "c1".to_owned(),
            detail: "git merge failed".to_owned(),
            in_update,
            tries_again: false,
        }),
        ..later(TaskState::Passed, vec![closed(1, None)])
    };
    let changed = later(TaskState::Passed, vec![earlier(1, Some("c1"), Some("c2"))]);
    assert!(changed.needs_update());
    assert!(failed(true).needs_update());
    assert!(!failed(false).needs_update());
    assert!(!later(TaskState::Passed, vec![closed(1, None)]).needs_update());
}

#[test]
fn an_update_can_bring_in_a_change_or_a_merge_but_not_a_merge_after_the_push() {
    let task = |earlier| later(TaskState::Passed, vec![earlier]);
    let pushed = |earlier| Task {
        pull_request: Some(sample_pull_request()),
        ..task(earlier)
    };
    let merged = || closed(1, Some(TaskState::Merged));
    let changed = || earlier(1, Some("c1"), Some("c2"));

    assert!(!task(closed(1, None)).may_need_update());
    assert!(!task(closed(1, Some(TaskState::Dropped))).may_need_update());
    assert!(task(merged()).may_need_update());
    assert!(!pushed(merged()).may_need_update());
    assert!(task(changed()).may_need_update());
    assert!(pushed(changed()).may_need_update());

    // Nook tried to bring the merge in after the push, and could not.
    let failed = |earlier, in_update| Task {
        push_failed: Some(PushFailed {
            commit: "c1".to_owned(),
            detail: "git merge failed".to_owned(),
            in_update,
            tries_again: false,
        }),
        ..pushed(earlier)
    };
    assert!(failed(merged(), true).may_need_update());
    assert!(!failed(merged(), false).may_need_update());
    assert!(!failed(closed(1, None), true).may_need_update());
}

/// Task 2 in `state`, whose earlier task has not changed. The base branch conflicts with it.
fn conflicts_with_base(state: TaskState) -> Task {
    Task {
        update_conflict: Some(Box::new(sample_base_conflict())),
        ..later(state, vec![closed(1, None)])
    }
}

/// `nook task update` would refuse.
#[test]
fn a_conflict_with_the_base_branch_does_not_ask_for_an_update() {
    let task = conflicts_with_base(TaskState::NeedsReview);
    assert_eq!(task.base_conflict(), Some(&sample_base_conflict()));
    assert!(!task.conflicts_with_earlier());
    assert!(!task.is_behind());
    assert!(!task.needs_update());
    assert!(!task.may_need_update());

    // Also not for what an update could bring in. The conflict comes first.
    for news in [
        closed(1, Some(TaskState::Merged)),
        earlier(1, Some("c1"), Some("c2")),
    ] {
        let earlier = vec![news];
        let mut task = Task {
            earlier,
            ..task.clone()
        };
        assert!(!task.may_need_update());
        task.update_conflict = None;
        assert!(task.may_need_update());
    }

    let with_earlier = Task {
        update_conflict: Some(Box::new(sample_conflict())),
        ..task
    };
    assert_eq!(with_earlier.base_conflict(), None);
    assert!(with_earlier.conflicts_with_earlier());
}

#[test]
fn a_task_that_has_ended_says_once_that_the_base_branch_conflicts() {
    let about = "the last changes of main conflict in src/lib.rs".to_owned();
    for (state, says) in [
        (TaskState::Failed, true),
        (TaskState::NeedsReview, true),
        (TaskState::Verifying, false),
        (TaskState::Dropped, false),
    ] {
        let task = conflicts_with_base(state);
        assert_eq!(task.too_early(), Some(about.clone()));
        assert_eq!(task.about_earlier(), says.then(|| about.clone()), "{state}");
    }
    let found = Task {
        reason: about,
        ..conflicts_with_base(TaskState::NeedsReview)
    };
    assert_eq!(found.about_earlier(), None);
}

#[test]
fn a_pull_request_waits_for_every_earlier_task_that_is_not_merged() {
    let too_early = |earlier| later(TaskState::Passed, earlier).too_early();
    let merged = || closed(1, Some(TaskState::Merged));

    assert_eq!(too_early(Vec::new()), None);
    assert_eq!(too_early(vec![merged()]), None);
    // Nothing of it is ever merged.
    assert_eq!(too_early(vec![merged(), earlier(3, None, None)]), None);
    for (earlier, says) in [
        (
            vec![merged(), closed(3, None)],
            "it waits for the merge of task 3",
        ),
        (
            vec![closed(1, None), closed(3, Some(TaskState::Dropped))],
            "it waits for the merge of task 1 and task 3 (dropped)",
        ),
    ] {
        assert_eq!(too_early(earlier).as_deref(), Some(says));
    }
}

#[test]
fn an_open_pull_request_waits_for_a_change_but_not_for_a_merge() {
    let task = |earlier, status| Task {
        pull_request: Some(sample_pull_request()),
        pull_request_status: status,
        ..later(TaskState::Passed, vec![earlier])
    };
    let waits = Some("it waits for the merge of task 1".to_owned());
    for (status, expected) in [
        (None, None),
        (Some(status(PullRequestState::Open)), None),
        (Some(status(PullRequestState::Closed)), waits),
    ] {
        assert_eq!(task(closed(1, None), status).too_early(), expected);
    }
    let changed = task(
        earlier(1, Some("c1"), Some("c2")),
        Some(status(PullRequestState::Open)),
    );
    let says = "task 1 has commit c2 now, and this one has its commit c1";
    assert_eq!(changed.too_early().as_deref(), Some(says));
    let conflicts = Task {
        update_conflict: Some(Box::new(sample_conflict())),
        ..task(closed(1, None), Some(status(PullRequestState::Open)))
    };
    let says = "the last changes of task 1 conflict in src/lib.rs";
    assert_eq!(conflicts.too_early().as_deref(), Some(says));
}

#[test]
fn a_task_says_that_its_pull_request_waits_only_if_one_would_open() {
    let task = |state| Task {
        commit: Some("c2".to_owned()),
        ..later(state, vec![closed(1, None)])
    };
    let waits = Some("it waits for the merge of task 1".to_owned());
    assert_eq!(task(TaskState::Passed).about_earlier(), waits);
    assert_eq!(task(TaskState::NeedsReview).about_earlier(), None);
    let failed = PushFailed {
        commit: "c2".to_owned(),
        detail: "no remote".to_owned(),
        in_update: false,
        tries_again: false,
    };
    let failed = Task {
        push_failed: Some(failed),
        ..task(TaskState::Passed)
    };
    assert_eq!(failed.about_earlier(), None);
}

#[test]
fn a_task_that_has_ended_says_how_the_first_earlier_one_changed() {
    let changed = || {
        vec![
            earlier(1, Some("c1"), Some("c1")),
            earlier(3, Some("c3"), Some("c4")),
            earlier(5, Some("c5"), Some("c6")),
        ]
    };
    let about = "task 3 has commit c4 now, and this one has its commit c3".to_owned();
    for (state, says) in [
        (TaskState::Passed, true),
        (TaskState::NeedsReview, true),
        (TaskState::Failed, true),
        (TaskState::Error, true),
        (TaskState::Verifying, false),
        (TaskState::Running, false),
        (TaskState::Merged, false),
        (TaskState::Dropped, false),
    ] {
        let task = later(state, changed());
        assert_eq!(task.about_earlier(), says.then(|| about.clone()), "{state}");
    }
    let unchanged = vec![earlier(1, Some("c1"), Some("c1"))];
    assert_eq!(later(TaskState::Passed, unchanged).about_earlier(), None);
    let found = Task {
        reason: format!("signals: {about}"),
        ..later(TaskState::NeedsReview, changed())
    };
    assert_eq!(found.about_earlier(), None);
}

#[test]
fn what_the_earlier_tasks_have_now_is_looked_up_in_the_others() {
    let first = Task {
        commit: Some("c2".to_owned()),
        ..task(TaskState::Passed)
    };
    let both = vec![earlier(1, Some("c1"), Some("c1")), earlier(9, None, None)];
    let mut tasks = BTreeMap::from([(id(1), first), (id(2), later(TaskState::Running, both))]);

    let mut links = Links::of(&tasks);
    look(&mut tasks, &mut links);

    let found = &tasks[&id(2)].earlier;
    assert_eq!(found[0], earlier(1, Some("c1"), Some("c2")));
    assert_eq!(
        found[1],
        earlier(9, None, None),
        "it is not one of the tasks"
    );
    let taken = Taken {
        task: id(1),
        commit: Some("c1".to_owned()),
    };
    assert_eq!(Earlier::from(taken), earlier(1, Some("c1"), Some("c1")));
}

#[test]
fn a_conflict_is_known_as_long_as_every_earlier_task_has_the_commit_that_it_is_with() {
    let mut conflict = sample_conflict();
    conflict.built_on.of.push(Taken {
        task: id(3),
        commit: None,
    });
    for (commit, is_known) in [("c2", true), ("c3", false)] {
        let first = Task {
            commit: Some(commit.to_owned()),
            ..task(TaskState::Passed)
        };
        let both = vec![earlier(1, Some("c1"), Some("c2")), earlier(3, None, None)];
        let second = Task {
            update_conflict: Some(Box::new(conflict.clone())),
            ..later(TaskState::Passed, both)
        };
        let mut tasks = BTreeMap::from([(id(1), first), (id(2), second)]);

        let mut links = Links::of(&tasks);
        look(&mut tasks, &mut links);

        let found = tasks[&id(2)].update_conflict.is_some();
        assert_eq!(found, is_known, "{commit}");
    }
}

#[test]
fn a_conflict_with_the_base_branch_is_known_also_if_an_earlier_task_changes() {
    let first = Task {
        commit: Some("c3".to_owned()),
        ..task(TaskState::Passed)
    };
    let second = conflicts_with_base(TaskState::NeedsReview);
    let mut tasks = BTreeMap::from([(id(1), first), (id(2), second)]);

    let mut links = Links::of(&tasks);
    look(&mut tasks, &mut links);

    let second = &tasks[&id(2)];
    assert_eq!(second.base_conflict(), Some(&sample_base_conflict()));
    // The reason of the state and a signal have the conflict already.
    let says = "task 1 has commit c3 now, and this one has its commit c1";
    assert_eq!(second.too_early().as_deref(), Some(says));
}
