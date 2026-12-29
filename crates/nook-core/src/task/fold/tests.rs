use std::time::{Duration, UNIX_EPOCH};

use crate::account::event::samples::sample_account;
use crate::activity::Activity;
use crate::check::event::samples::{sample_result, sample_waiting};
use crate::commit::event::samples::sample_diff;
use crate::earlier::event::UpdateConflict;
use crate::earlier::event::samples::{
    sample_base_conflict, sample_built_on, sample_conflict, sample_task_conflict,
};
use crate::event::{
    AccountTaken, BuiltOn, CheckOutcome, CheckResult, CheckStarted, CommitRecorded, Decider,
    Decision, DiffSummary, Event, RecordedEvent, Rescheduled, Retry, StateChanged, TaskCreated,
    Verdict,
};
use crate::pull_request::PullRequestStatus;
use crate::pull_request::event::samples::{
    sample_pull_request, sample_push_failed, sample_status, sample_unreachable,
};
use crate::queue::{Priority, Turn};
use crate::store::fixture::{created, recorded};
use crate::taken_in::event::samples::sample_taken_in;
use crate::task::event::samples::sample_limit;
use crate::task::history::History;
use crate::task::samples::task;
use crate::task::{LimitStop, Task, TaskId, TaskState};
use crate::transition::Trigger;

/// A task in `state` of which everything is known that an event can take away.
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
        ..expected
    };
    assert_eq!(verifying, expected);

    let decision = Decision {
        by: Decider::User,
        commit: "c1".to_owned(),
        verdict: Verdict::Approved { reason: None },
    };
    let approve = Trigger::Approve;
    let (approved, expected) = changed(TaskState::NeedsReview, approve, Some(decision));
    assert_eq!(
        approved,
        Task {
            note: None,
            ..expected
        }
    );

    let (again, expected) = changed(TaskState::Failed, Trigger::Retry, None);
    assert_eq!(
        again,
        Task {
            runs: 2,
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
            // The checks begin anew, and what the earlier ones said does not count.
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
    // The task ended in another way since.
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
        // No agent ran.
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
fn the_agent_of_a_task_is_that_of_its_last_run_that_has_one() {
    let step = |from, trigger| StateChanged::new(from, trigger, "why".to_owned()).unwrap();
    let named = |agent: Option<&str>| {
        Event::Rescheduled(Rescheduled {
            priority: Priority::Normal,
            after: Vec::new(),
            sets_priority: false,
            agent: agent.map(str::to_owned),
        })
    };
    let retry = step(TaskState::Error, Trigger::Retry).with_retry(Retry {
        prompt: None,
        agent: "third".to_owned(),
        interactive: false,
        fix: Vec::new(),
    });
    let fails = || Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationFailed));
    let new = TaskCreated {
        agent: Some("first".to_owned()),
        ..created("nook/1")
    };
    let events = [
        (Event::TaskCreated(new), "first"),
        (named(None), "first"),
        (named(Some("second")), "second"),
        (fails(), "second"),
        (Event::StateChanged(retry), "third"),
        (fails(), "third"),
        // The checks alone have no agent.
        (
            Event::StateChanged(step(TaskState::Error, Trigger::Recheck)),
            "third",
        ),
    ];
    let mut task = None;
    let mut so_far = Vec::new();
    for (event, agent) in events {
        so_far.push(event);
        let recorded = recorded(so_far.clone());
        task = Task::after(task, recorded.last().unwrap());
        assert_eq!(task.as_ref().unwrap().agent.as_deref(), Some(agent));
        // The history says the same.
        assert_eq!(History::read(recorded).agent(), Some(agent));
    }
}

#[test]
fn a_task_whose_last_diff_is_empty_has_no_commit() {
    let before = known(TaskState::Running);
    let diff = sample_diff();
    assert_eq!(
        after(&before, Event::DiffSummaryRecorded(diff.clone())),
        before
    );
    let empty = DiffSummary {
        files: Vec::new(),
        ..diff
    };
    let expected = Task {
        commit: None,
        ..before.clone()
    };
    assert_eq!(after(&before, Event::DiffSummaryRecorded(empty)), expected);
}

/// #644: what an agent left is compared with other tasks, although Nook has not committed it.
#[test]
fn a_task_has_uncommitted_files_from_the_start_of_an_agent_until_they_are_recorded_or_gone() {
    use TaskState::{
        Dropped, Error, Failed, NeedsReview, Passed, Preparing, Queued, Running, Verifying,
    };
    let with = |(was_uncommitted, is_uncommitted)| Task {
        is_uncommitted,
        was_uncommitted,
        ..known(Passed)
    };
    let to = |from, to, back_from| {
        let change = StateChanged::new(Passed, Trigger::Drop, "why".to_owned()).unwrap();
        Event::StateChanged(StateChanged {
            from,
            to,
            back_from,
            ..change
        })
    };
    let empty = DiffSummary {
        files: Vec::new(),
        ..sample_diff()
    };
    let commit = CommitRecorded {
        commit: "c2".to_owned(),
        created: true,
    };
    // After none, after some of the last agent, and after some that were there before it.
    for (event, expected) in vec![
        (to(Preparing, Running, None), [true, true, true]),
        // Also if it was stopped or has failed, and while it waits for its next run.
        (to(Running, Error, None), [false, true, true]),
        (to(Running, Verifying, None), [false, true, true]),
        (to(Error, Queued, None), [false, true, true]),
        (to(Queued, Preparing, None), [false, true, true]),
        // Nothing happened, or the conversation was gone. What was there before still is.
        (
            to(Running, NeedsReview, Some(Verifying)),
            [false, false, true],
        ),
        (to(Running, Passed, None), [false, false, true]),
        (to(Running, Failed, None), [false, false, true]),
        (to(Running, Error, Some(Running)), [false, false, true]),
        // No agent has worked since.
        (to(Preparing, Failed, None), [false, true, true]),
        (to(Error, Dropped, None), [false, false, false]),
        (Event::CommitRecorded(commit), [false, false, false]),
        (Event::DiffSummaryRecorded(empty), [false, false, false]),
        (
            Event::DiffSummaryRecorded(sample_diff()),
            [false, true, true],
        ),
    ] {
        let found = [(false, false), (false, true), (true, true)]
            .map(|before| after(&with(before), event.clone()).is_uncommitted);
        assert_eq!(found, expected, "{event:?}");
    }
    // The start of an agent keeps what was there.
    for before in [false, true] {
        let works = after(&with((!before, before)), to(Preparing, Running, None));
        let gone = after(&works, to(Running, Failed, None));
        assert_eq!(gone.is_uncommitted, before);
    }
}

#[test]
fn a_conflict_with_newer_changes_ends_once_it_is_solved_or_approved() {
    // Another commit is still behind an earlier task, but nothing else says that the base branch
    // conflicts.
    for (conflict, outlives_a_commit) in [
        (sample_conflict(), false),
        (sample_base_conflict(), true),
        (sample_task_conflict(), true),
    ] {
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

/// The details would say otherwise that the changes of the other task were taken in.
#[test]
fn a_task_that_is_approved_with_a_conflict_lacks_the_changes_until_it_gets_them() {
    let approve = || {
        let decision = Decision {
            by: Decider::User,
            commit: "c1".to_owned(),
            verdict: Verdict::Approved { reason: None },
        };
        let decided = StateChanged::decided(TaskState::NeedsReview, decision);
        Event::StateChanged(decided.unwrap())
    };
    let taken = after(
        &task(TaskState::NeedsReview),
        Event::TaskTakenIn(sample_taken_in()),
    );
    let with = |conflict| after(&taken, Event::UpdateConflicted(Box::new(conflict)));
    let merged = UpdateConflict {
        left_in: Some("c1".to_owned()),
        ..sample_task_conflict()
    };
    for (before, is_missing) in [
        (with(sample_task_conflict()), true),
        (with(merged), false),
        (with(sample_base_conflict()), false),
        (taken.clone(), false),
    ] {
        assert!(!before.taken_in[0].is_missing);
        assert_eq!(after(&before, approve()).taken_in[0].is_missing, is_missing);
    }

    let lacks = after(&with(sample_task_conflict()), approve());
    // Another approval changes nothing about it.
    let again = Task {
        state: TaskState::NeedsReview,
        ..lacks.clone()
    };
    assert!(after(&again, approve()).taken_in[0].is_missing);
    let nothing = BuiltOn {
        of: Vec::new(),
        ..sample_built_on()
    };
    let gets = |built_on| after(&lacks, Event::ChangesTaken(built_on)).taken_in[0].is_missing;
    assert!(gets(nothing));
    // Taking in the base branch says again what is known of the other task.
    let mut same = sample_built_on();
    same.of[0].commit = None;
    assert!(gets(same));
    let mut of_another = sample_built_on();
    of_another.of[0].task = TaskId::new(9).unwrap();
    assert!(gets(of_another));
    assert!(!gets(sample_built_on()));
}

/// Otherwise the task would still ask for a fix, and wait for the other one before its pull request.
#[test]
fn a_task_that_does_not_come_after_another_one_anymore_does_not_lack_its_changes_either() {
    let [id, other] = [1, 9].map(|id| TaskId::new(id).unwrap());
    let taken = after(
        &task(TaskState::Queued),
        Event::TaskTakenIn(sample_taken_in()),
    );
    let with = |conflict| after(&taken, Event::UpdateConflicted(Box::new(conflict)));
    let open = with(sample_task_conflict());
    let merged = with(UpdateConflict {
        left_in: Some("c1".to_owned()),
        ..sample_task_conflict()
    });
    let with_base = with(sample_base_conflict());
    let solved = after(&taken, Event::ChangesTaken(sample_built_on()));
    // One that was not taken in and has changed nothing.
    let mut two = taken.clone();
    let mut empty = two.earlier[0].clone();
    empty.task = other;
    two.earlier.push(empty);
    for (name, before, needs, conflicts, earlier) in [
        ("open", &open, vec![], false, vec![]),
        ("still needed", &open, vec![id], true, vec![id]),
        ("in the branch", &merged, vec![], true, vec![id]),
        ("with the base branch", &with_base, vec![], true, vec![]),
        ("missing", &taken, vec![], false, vec![]),
        ("solved", &solved, vec![], false, vec![id]),
        ("another one", &two, vec![], false, vec![other]),
    ] {
        let rescheduled = Rescheduled {
            priority: Priority::Normal,
            after: needs,
            sets_priority: false,
            agent: None,
        };
        let found = after(before, Event::Rescheduled(rescheduled));
        assert_eq!(found.update_conflict.is_some(), conflicts, "{name}");
        let left: Vec<_> = found.earlier.iter().map(|it| it.task).collect();
        assert_eq!(left, earlier, "{name}");
    }
}

#[test]
fn a_task_that_does_not_come_after_another_one_anymore_has_not_taken_it_in() {
    let taken = after(
        &task(TaskState::Queued),
        Event::TaskTakenIn(sample_taken_in()),
    );
    for (needs, expected) in [(taken.after.clone(), 1), (Vec::new(), 0)] {
        let rescheduled = Rescheduled {
            priority: Priority::Normal,
            after: needs,
            sets_priority: false,
            agent: None,
        };
        let found = after(&taken, Event::Rescheduled(rescheduled));
        assert_eq!(found.taken_in.len(), expected);
    }
}

#[test]
fn a_new_pull_request_and_an_answer_of_github_take_the_place_of_what_was_known() {
    let before = known(TaskState::Passed);
    let status = PullRequestStatus {
        commit: "c2".to_owned(),
        ..sample_status()
    };
    let answered = Task {
        pull_request_status: Some(status.clone()),
        pull_request_unreachable: None,
        ..before.clone()
    };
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
        ..answered
    };
    assert_eq!(
        after(&before, Event::PullRequestRecorded(pull_request)),
        expected
    );
}
