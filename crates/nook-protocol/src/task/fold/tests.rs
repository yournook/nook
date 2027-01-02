use std::collections::BTreeMap;
use std::time::{Duration, UNIX_EPOCH};

use crate::account::event::samples::sample_account;
use crate::activity::Activity;
use crate::check::event::samples::{sample_result, sample_waiting};
use crate::commit::event::samples::sample_diff;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

use super::{Links, fold_unarranged, miss};
use crate::earlier::event::samples::{sample_base_conflict, sample_conflict};
use crate::event::samples::{change, created};
use crate::event::{
    AccountTaken, BuiltOn, CheckOutcome, CheckResult, CheckStarted, CommitRecorded, Decider,
    Decision, DiffSummary, Event, RecordedEvent, StateChanged, Taken, UpdateConflict, Verdict,
};
use crate::pull_request::event::samples::{
    sample_pull_request, sample_push_failed, sample_status, sample_unreachable,
};
use crate::pull_request::{Merging, PullRequestState, PullRequestStatus};
use crate::queue::Turn;
use crate::task::event::samples::sample_limit;
use crate::task::samples::task;
use crate::task::{LimitStop, Task, TaskId, TaskState};
use crate::tokens::Tokens;
use crate::transition::Trigger;

fn known(state: TaskState) -> Task {
    Task {
        running_check: Some(started("lint")),
        waiting_check: Some(Box::new(sample_waiting(None))),
        checks_passed: Some(true),
        commit: Some("c1".to_owned()),
        pull_request: Some(sample_pull_request()),
        pull_request_status: Some(sample_status()),
        pull_request_unreachable: Some(sample_unreachable()),
        push_failed: Some(sample_push_failed()),
        note: Some("look at the docs".to_owned()),
        account: Some(sample_account().id),
        activity: Some(Activity {
            last_output: None,
            last_operation: None,
            waits_for_user: true,
        }),
        ..task(state)
    }
}

fn started(name: &str) -> CheckStarted {
    CheckStarted {
        name: name.to_owned(),
        number: 1,
        total: 2,
    }
}

fn after(before: &Task, event: Event) -> Task {
    let recorded = RecordedEvent {
        seq: 9,
        task: before.id,
        recorded_at: UNIX_EPOCH + Duration::from_secs(9),
        event,
    };
    Task::after(Some(before.clone()), &recorded).unwrap()
}

fn at_rest(task: Task) -> Task {
    Task {
        running_check: None,
        waiting_check: None,
        activity: None,
        ..task
    }
}

#[test]
fn a_change_of_state_ends_what_was_said_about_the_state_before() {
    let changed = |from, trigger, decision| {
        let mut change = StateChanged::new(from, trigger, "why".to_owned()).unwrap();
        change.decision = decision;
        let before = known(from);
        let expected = Task {
            state: change.to,
            reason: "why".to_owned(),
            state_since: UNIX_EPOCH + Duration::from_secs(9),
            state_event: 9,
            previous_state: Some(from),
            push_failed: None,
            ..at_rest(before.clone())
        };
        (after(&before, Event::StateChanged(change)), expected)
    };

    let (dropped, expected) = changed(TaskState::Passed, Trigger::Drop, None);
    assert_eq!(dropped, expected);

    let (verifying, expected) = changed(TaskState::Running, Trigger::AgentSucceeded, None);
    let expected = Task {
        checks_passed: None,
        // Nothing says that its agent started, but it succeeded.
        tokens: verifying.tokens.clone(),
        ..expected
    };
    assert_eq!(verifying, expected);
    assert_eq!(verifying.tokens.sum(), Some(Tokens::UNKNOWN));

    let decision = Decision {
        by: Decider::User,
        commit: "c1".to_owned(),
        verdict: Verdict::Approved { reason: None },
    };
    let approve = Trigger::Approve;
    let (approved, expected) = changed(TaskState::NeedsReview, approve, Some(decision));
    let mut merging = Merging::default();
    merging.note_need();
    assert_eq!(
        approved,
        Task {
            note: None,
            merging: Box::new(merging),
            ..expected
        }
    );

    let (again, expected) = changed(TaskState::Failed, Trigger::Retry, None);
    assert_eq!(
        again,
        Task {
            runs: 2,
            unasked_runs: 0,
            run_event: 9,
            ..expected
        }
    );
}

#[test]
fn a_task_that_stays_in_its_state_has_been_there_as_long_as_before() {
    for (state, trigger, before_that) in [
        (TaskState::Queued, Trigger::ResourcesLow, TaskState::Failed),
        (
            TaskState::Verifying,
            Trigger::ChecksRestarted,
            TaskState::Running,
        ),
    ] {
        let before = Task {
            previous_state: Some(before_that),
            turn: (state.is_pending()).then(|| Box::new(Turn::new(UNIX_EPOCH))),
            ..known(state)
        };
        let change = StateChanged::new(state, trigger, "why".to_owned()).unwrap();
        let expected = Task {
            reason: "why".to_owned(),
            state_event: 9,
            push_failed: None,
            checks_passed: before.checks_passed.filter(|_| state.is_pending()),
            ..at_rest(before.clone())
        };
        assert_eq!(after(&before, Event::StateChanged(change)), expected);
    }
}

#[test]
fn a_limit_is_known_until_an_agent_of_the_task_ends_in_another_way() {
    let change = |from, trigger| StateChanged::new(from, trigger, "why".to_owned()).unwrap();
    let limit = Some(sample_limit());
    let stop = change(TaskState::Running, Trigger::AgentFailed).with_usage_limit(limit);
    let stopped = after(&task(TaskState::Running), Event::StateChanged(stop.clone()));
    let known = Some(LimitStop {
        limit: sample_limit(),
        account: None,
        at: UNIX_EPOCH + Duration::from_secs(9),
        is_last_end: true,
    });
    assert_eq!(stopped.stopped_at_limit, known);

    // The other changes come later, and must not make the stop look newer.
    let earlier = Some(LimitStop {
        limit: sample_limit(),
        account: Some(sample_account().id),
        at: UNIX_EPOCH,
        is_last_end: true,
    });
    let before_that = earlier.map(|stop| LimitStop {
        is_last_end: false,
        ..stop
    });
    let left = |change: StateChanged| {
        let before = Task {
            stopped_at_limit: earlier,
            ..task(change.from)
        };
        after(&before, Event::StateChanged(change)).stopped_at_limit
    };
    for (from, trigger) in [
        (TaskState::Error, Trigger::Retry),
        (TaskState::Error, Trigger::Talk),
        (TaskState::Preparing, Trigger::PreparationSucceeded),
    ] {
        assert_eq!(left(change(from, trigger)), earlier, "{trigger}");
    }
    for (from, trigger) in [
        (TaskState::Error, Trigger::Drop),
        (TaskState::Preparing, Trigger::PreparationFailed),
        (TaskState::Verifying, Trigger::DaemonCrashed),
        (TaskState::Preparing, Trigger::ConversationGone),
        (TaskState::Running, Trigger::ConversationGone),
    ] {
        assert_eq!(left(change(from, trigger)), before_that, "{trigger}");
    }
    assert_eq!(left(StateChanged::back_to(stop)), earlier);
    let mut lost = stopped;
    lost.lose_state("not readable".to_owned());
    assert!(!lost.stopped_at_limit.unwrap().is_last_end);
    for trigger in [Trigger::AgentSucceeded, Trigger::AgentFailed] {
        assert_eq!(left(change(TaskState::Running, trigger)), None, "{trigger}");
    }
}

#[test]
fn a_limit_is_that_of_the_account_that_the_run_took() {
    let work = sample_account();
    let taken = |account| Event::AccountTaken(AccountTaken { account });
    let starts = Trigger::PreparationSucceeded;
    let running = StateChanged::new(TaskState::Preparing, starts, "why".to_owned()).unwrap();
    let stop = StateChanged::new(TaskState::Running, Trigger::AgentFailed, "why".to_owned());
    let stop = stop.unwrap().with_usage_limit(Some(sample_limit()));
    let stopped_with = |task: &Task| {
        let stopped = after(task, Event::StateChanged(stop.clone()));
        stopped.stopped_at_limit.unwrap().account
    };

    let first = after(&task(TaskState::Running), taken(Some(work.clone())));
    assert_eq!(first.account, Some(work.id));
    assert_eq!(stopped_with(&first), Some(work.id));

    let preparing = Task {
        account: Some(work.id),
        ..task(TaskState::Preparing)
    };
    let next = after(&preparing, Event::StateChanged(running));
    assert_eq!((next.account, stopped_with(&next)), (None, None));
    assert_eq!(after(&first, taken(None)).account, None);
}

#[test]
fn only_one_check_runs_or_waits_and_none_after_a_result() {
    let before = known(TaskState::Verifying);
    let none = at_rest(before.clone());
    let running = Task {
        running_check: Some(started("test")),
        gate_cut_off: true,
        ..none.clone()
    };
    let waiting = Task {
        waiting_check: Some(Box::new(sample_waiting(None))),
        ..none.clone()
    };
    assert_eq!(
        after(&before, Event::CheckStarted(started("test"))),
        running
    );
    assert_eq!(
        after(&before, Event::CheckWaiting(sample_waiting(None))),
        waiting
    );

    for (earlier, outcome, passed) in [
        (None, CheckOutcome::Passed, true),
        (Some(true), CheckOutcome::Passed, true),
        (Some(true), CheckOutcome::Failed, false),
        (Some(false), CheckOutcome::Passed, false),
    ] {
        let before = Task {
            checks_passed: earlier,
            ..before.clone()
        };
        let result = CheckResult {
            outcome,
            ..sample_result()
        };
        let mut expected = Task {
            checks_passed: Some(passed),
            ..none.clone()
        };
        expected.retries.note_result(&result);
        assert_eq!(after(&before, Event::CheckResult(result)), expected);
    }
}

#[test]
fn a_task_whose_last_diff_is_empty_has_no_commit() {
    let before = known(TaskState::Running);
    let with = |diff: DiffSummary, commit: Option<String>| {
        let mut expected = Task {
            commit,
            ..before.clone()
        };
        expected.merging.note_changes(&diff);
        assert_eq!(after(&before, Event::DiffSummaryRecorded(diff)), expected);
    };
    with(sample_diff(), before.commit.clone());
    let empty = DiffSummary {
        files: Vec::new(),
        ..sample_diff()
    };
    with(empty, None);
}

#[test]
fn a_conflict_with_newer_changes_ends_once_it_is_solved_or_approved() {
    // Another commit is still behind an earlier task, but nothing else says that the base branch
    // conflicts.
    for (conflict, outlives_a_commit) in
        [(sample_conflict(), false), (sample_base_conflict(), true)]
    {
        let found = Event::UpdateConflicted(Box::new(conflict.clone()));
        let before = after(&task(TaskState::NeedsReview), found);
        assert_eq!(before.update_conflict, Some(Box::new(conflict.clone())));
        let is_known = |event| after(&before, event).update_conflict.is_some();

        let recorded = |commit: &str| {
            Event::CommitRecorded(CommitRecorded {
                commit: commit.to_owned(),
                created: true,
            })
        };
        assert!(is_known(recorded(&conflict.commit)));
        assert_eq!(is_known(recorded("another")), outlives_a_commit);
        assert!(!is_known(Event::ChangesTaken(conflict.built_on)));
        assert!(is_known(Event::DiffSummaryRecorded(sample_diff())));
        let nothing = DiffSummary {
            files: Vec::new(),
            ..sample_diff()
        };
        assert!(!is_known(Event::DiffSummaryRecorded(nothing)));
        let decided = |verdict| {
            let decision = Decision {
                by: Decider::User,
                commit: "c1".to_owned(),
                verdict,
            };
            let decided = StateChanged::decided(TaskState::NeedsReview, decision);
            Event::StateChanged(decided.unwrap())
        };
        assert!(!is_known(decided(Verdict::Approved { reason: None })));
        let reason = "wrong".to_owned();
        assert!(is_known(decided(Verdict::Rejected { reason })));
    }
}

#[test]
fn a_new_pull_request_and_an_answer_of_github_take_the_place_of_what_was_known() {
    let before = known(TaskState::Passed);
    let status = PullRequestStatus {
        commit: "c2".to_owned(),
        ..sample_status()
    };
    let mut answered = Task {
        pull_request_status: Some(status.clone()),
        pull_request_unreachable: None,
        ..before.clone()
    };
    answered.merging.note_status(&status);
    let observed = Event::PullRequestObserved(Box::new(status));
    assert_eq!(after(&before, observed), answered);
    let unreachable = Event::PullRequestUnreachable(sample_unreachable());
    let expected = Task {
        pull_request_unreachable: Some(sample_unreachable()),
        ..answered.clone()
    };
    assert_eq!(after(&answered, unreachable), expected);

    let mut pull_request = sample_pull_request();
    pull_request.number += 1;
    let expected = Task {
        pull_request: Some(pull_request.clone()),
        pull_request_status: None,
        push_failed: None,
        // What GitHub said about the merge of another one does not count.
        merging: before.merging.clone(),
        ..answered
    };
    assert_eq!(
        after(&before, Event::PullRequestRecorded(pull_request)),
        expected
    );
}

fn commits() -> impl Strategy<Value = String> {
    select(vec!["c1", "c2"]).prop_map(str::to_owned)
}

fn tasks() -> impl Strategy<Value = TaskId> {
    (1..=5_u64).prop_map(|id| TaskId::new(id).unwrap())
}

fn built_on() -> impl Strategy<Value = BuiltOn> {
    let taken = (tasks(), commits()).prop_map(|(task, commit)| Taken {
        task,
        commit: Some(commit),
    });
    vec(taken, 0..3).prop_map(|of| BuiltOn {
        start: "ba5e2".to_owned(),
        of,
        from_github: None,
    })
}

/// `None` is a change of the state that cannot be read.
fn events() -> impl Strategy<Value = Option<Event>> {
    use TaskState::{Cleaned, Dropped, Merged, NeedsReview, Passed, Running};
    let states = select(vec![Running, Passed, Merged, Dropped, Cleaned]);
    let answers = select(vec![PullRequestState::Merged, PullRequestState::Closed]);
    let approved = Decision {
        by: Decider::User,
        commit: "c1".to_owned(),
        verdict: Verdict::Approved { reason: None },
    };
    let approved = StateChanged::decided(NeedsReview, approved).unwrap();
    let nothing = DiffSummary {
        files: Vec::new(),
        ..sample_diff()
    };
    let bases = select(vec![None, Some("main".into())]);
    prop_oneof![
        Just(None),
        Just(Some(Event::TaskCreated(created("nook/1")))),
        states.prop_map(|to| Some(Event::StateChanged(change(Passed, to, "it changed")))),
        Just(Some(Event::StateChanged(approved))),
        commits().prop_map(|commit| {
            let created = true;
            Some(Event::CommitRecorded(CommitRecorded { commit, created }))
        }),
        Just(Some(Event::DiffSummaryRecorded(nothing))),
        answers.prop_map(|state| {
            let answer = PullRequestStatus {
                state,
                ..sample_status()
            };
            Some(Event::PullRequestObserved(Box::new(answer)))
        }),
        Just(Some(Event::PullRequestRecorded(sample_pull_request()))),
        built_on().prop_map(|built_on| Some(Event::ChangesTaken(built_on))),
        (commits(), built_on(), bases).prop_map(|(commit, built_on, base)| {
            let conflict = UpdateConflict {
                commit,
                built_on,
                base,
                ..sample_conflict()
            };
            Some(Event::UpdateConflicted(Box::new(conflict)))
        }),
    ]
}

fn look_at_all(tasks: &mut BTreeMap<TaskId, Task>) {
    let before = tasks.clone();
    for task in tasks.values_mut() {
        for earlier in &mut task.earlier {
            let Some(now) = before.get(&earlier.task) else {
                continue;
            };
            let status = now.pull_request_status.as_ref();
            let is_merged = status.is_some_and(|it| it.state == PullRequestState::Merged);
            earlier.now.clone_from(&now.commit);
            earlier.closed = match now.state {
                TaskState::Merged if is_merged => Some(TaskState::Merged),
                TaskState::Dropped => Some(TaskState::Dropped),
                TaskState::Cleaned => Some(TaskState::Cleaned),
                _ => None,
            };
        }
        let earlier = &task.earlier;
        let is_now =
            |of: &Taken| { earlier.iter() }.any(|it| it.task == of.task && it.now == of.commit);
        if let Some(conflict) = &task.update_conflict
            && conflict.base.is_none()
            && !conflict.built_on.of.iter().all(is_now)
        {
            task.update_conflict = None;
        }
    }
}

proptest! {
    /// A client that has just got the tasks knows no links, and still comes to the same as the daemon.
    #[test]
    fn after_each_event_the_earlier_tasks_are_what_a_look_at_all_tasks_finds(
        events in vec((tasks(), events()), 0..60),
    ) {
        let mut expected = BTreeMap::new();
        let (mut folded, mut links) = (BTreeMap::new(), Links::default());
        for (seq, (task, event)) in (1..).zip(events) {
            let mut of_client = folded.clone();
            let mut new_links = Links::of(&folded);
            let both = [(&mut folded, &mut links), (&mut of_client, &mut new_links)];
            if let Some(event) = event {
                let recorded = RecordedEvent {
                    seq,
                    task,
                    recorded_at: UNIX_EPOCH,
                    event,
                };
                let after = Task::after(expected.remove(&task), &recorded);
                expected.extend(after.map(|task| (task.id, task)));
                if !matches!(
                    recorded.event,
                    Event::TaskCreated(_) | Event::PullRequestRecorded(_) | Event::UpdateConflicted(_)
                ) {
                    look_at_all(&mut expected);
                }
                for (tasks, links) in both {
                    let _ = fold_unarranged(tasks, links, &recorded);
                }
            } else {
                let reason = || "not valid".to_owned();
                if let Some(task) = expected.get_mut(&task) {
                    task.lose_state(reason());
                }
                for (tasks, links) in both {
                    let _ = miss(tasks, links, task, "state_changed", reason());
                }
            }
            prop_assert_eq!(&folded, &expected);
            prop_assert_eq!(&of_client, &expected);
        }
    }
}
