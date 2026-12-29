use CommitBy::{Agent, Person, Unknown};

use super::{lacks_passed_commit, may_be_to_follow, may_start_gates, starts_gates, to_follow};
use crate::by_hand::samples::{sample_by_hand, sample_line};
use crate::by_hand::{ByHand, CommitBy, NewCommit};
use crate::event::{
    BranchLeft, CommitRecorded, CommitsFound, Decider, Decision, Event, PullRequest, StateChanged,
    Verdict,
};
use crate::pull_request::event::samples::{sample_pull_request, sample_status};
use crate::pull_request::{PullRequestState, PullRequestStatus};
use crate::store::fixture::{created, recorded};
use crate::task::history::History;
use crate::task::samples::task;
use crate::task::{StoppedBy, Task, TaskState};
use crate::transition::Trigger;

/// The recorded commit of the task, and the last one of the person.
const RECORDED: &str = "c0ffee";
const NEW: &str = "ba5eba11";

/// New commits by these, the last of which is [`NEW`].
fn found(by: &[CommitBy]) -> ByHand {
    let commits = by.iter().rev().enumerate().map(|(older, &by)| NewCommit {
        line: match older {
            0 => sample_line(NEW, "Correct it"),
            _ => sample_line(&format!("older{older}"), "Begin to"),
        },
        by,
    });
    let mut commits: Vec<_> = commits.collect();
    commits.reverse();
    ByHand {
        commit: NEW.to_owned(),
        count: commits.len(),
        commits,
        from_base: false,
        lost: Vec::new(),
        after_run: true,
    }
}

fn failed(found: ByHand) -> Task {
    Task {
        commit: Some(RECORDED.to_owned()),
        by_hand: Some(Box::new(found)),
        ..task(TaskState::Failed)
    }
}

fn commit_recorded(commit: &str) -> Event {
    Event::CommitRecorded(CommitRecorded {
        commit: commit.to_owned(),
        created: false,
    })
}

/// The history of a task with the commit [`RECORDED`], and what came later.
fn history(events: Vec<Event>) -> History {
    let first = vec![
        Event::TaskCreated(created("nook/1")),
        commit_recorded(RECORDED),
    ];
    History::read(recorded([first, events].concat()))
}

/// So many runs, one after the other, were to take over `commit`, and each ended with `trigger`
/// before it had recorded that.
fn ended_before_the_gates(commit: &str, trigger: Trigger, runs: usize) -> History {
    let taken = ByHand {
        commit: commit.to_owned(),
        ..found(&[Person])
    };
    let run = [
        Event::CommitsTaken(Box::new(taken)),
        change(TaskState::Error, Trigger::Recheck),
        change(TaskState::Verifying, trigger),
    ];
    history(vec![run; runs].into_iter().flatten().collect())
}

fn change(from: TaskState, trigger: Trigger) -> Event {
    let change = StateChanged::new(from, trigger, "test".to_owned());
    Event::StateChanged(change.unwrap())
}

/// Nothing of the run before ran anymore if that `is_quiet`.
fn left(is_quiet: bool) -> Event {
    Event::BranchLeft(BranchLeft {
        commit: RECORDED.to_owned(),
        is_quiet,
    })
}

/// A run takes over what the branch had at `commit`, by these.
fn takes_over(commit: &str, by: &[CommitBy]) -> [Event; 2] {
    let taken = ByHand {
        commit: commit.to_owned(),
        ..found(by)
    };
    [
        Event::CommitsTaken(Box::new(taken)),
        change(TaskState::Failed, Trigger::Recheck),
    ]
}

/// The last run took over what the branch had at `commit`, by these.
fn taken_over(commit: &str, by: &[CommitBy]) -> History {
    history([vec![left(true)], takes_over(commit, by).to_vec()].concat())
}

fn status(state: PullRequestState, commit: &str) -> PullRequestStatus {
    PullRequestStatus {
        state,
        commit: commit.to_owned(),
        ..sample_status()
    }
}

#[test]
fn only_a_push_of_exactly_what_the_branch_has_starts_the_gates() {
    use PullRequestState::{Closed, Merged, Open};

    let somebody_else = "somebody else pushed";
    for (on_github, on_remote, starts, why) in [
        (None, Some(NEW), true, "it was pushed from here"),
        (None, None, false, "the branch was never pushed"),
        (None, Some(RECORDED), false, "it was only committed"),
        (None, Some("older1"), false, "they committed again later"),
        (Some((Open, NEW)), Some(NEW), true, "both say it"),
        (Some((Open, NEW)), None, true, "pushed from another clone"),
        (Some((Open, NEW)), Some(RECORDED), true, "the same"),
        (Some((Open, RECORDED)), Some(NEW), true, "an old answer"),
        (Some((Open, "older1")), Some(NEW), true, "the same"),
        (Some((Open, "earlier")), Some(NEW), true, "the same"),
        (Some((Open, "first")), Some(NEW), true, "a much older one"),
        (Some((Open, RECORDED)), Some(RECORDED), false, "no push"),
        (Some((Open, "other")), Some(NEW), false, somebody_else),
        (Some((Open, "other")), Some("other"), false, "the same"),
        (Some((Closed, NEW)), Some(NEW), false, "it was closed"),
        (Some((Merged, NEW)), Some(NEW), false, "it was merged"),
    ] {
        let mut task = failed(found(&[Person, Person]));
        if let Some((state, commit)) = on_github {
            task.pull_request = Some(PullRequest {
                commit: "earlier".to_owned(),
                ..sample_pull_request()
            });
            task.pull_request_status = Some(status(state, commit));
        }
        let history = history(vec![commit_recorded("first"), commit_recorded(RECORDED)]);
        assert_eq!(starts_gates(&task, &history, on_remote), starts, "{why}");
        // Only the history says who else pushed.
        let may = (starts || why == somebody_else).then_some(NEW);
        assert_eq!(may_start_gates(&task, on_remote), may, "{why}");
    }
    let nothing_new = Task {
        by_hand: None,
        ..failed(found(&[Person]))
    };
    assert!(!starts_gates(&nothing_new, &history(Vec::new()), Some(NEW)));
    assert_eq!(may_start_gates(&nothing_new, Some(NEW)), None);
}

#[test]
fn what_c_would_ask_about_starts_nothing_by_itself() {
    let person = || found(&[Person]);
    let rewritten = ByHand {
        lost: sample_by_hand().lost,
        ..person()
    };
    let too_many = ByHand {
        count: 300,
        ..person()
    };
    let with_base = ByHand {
        from_base: true,
        ..person()
    };
    let only_base = ByHand {
        from_base: true,
        ..found(&[])
    };
    for (found, after_none, after_a_person) in [
        (person(), true, true),
        (found(&[Person, Person]), true, true),
        (with_base, true, true),
        (rewritten, false, false),
        (too_many, false, false),
        (only_base, false, false),
        (found(&[Agent]), false, false),
        (found(&[Agent, Person]), false, false),
        (found(&[Unknown]), false, true),
        (found(&[Unknown, Person]), false, true),
        (found(&[Unknown, Agent]), false, false),
    ] {
        let task = failed(found);
        let starts = |history: &History| starts_gates(&task, history, Some(NEW));
        assert_eq!(starts(&history(Vec::new())), after_none, "{task:?}");
        let after = taken_over("before", &[Person]);
        assert_eq!(starts(&after), after_a_person, "{task:?}");
        // So a gate that commits and pushes does not start the gates without end.
        let after = taken_over("before", &[Unknown]);
        assert_eq!(starts(&after), after_none, "{task:?}");
        let may = after_a_person.then_some(NEW);
        assert_eq!(may_start_gates(&task, Some(NEW)), may, "{task:?}");
    }
}

/// The label of an older commit says nothing about what an agent left running since.
#[test]
fn what_came_during_the_gates_is_theirs_only_if_nothing_of_an_earlier_run_ran() {
    for (before, starts) in [
        (vec![left(true)], true),
        (vec![left(true), left(false)], false),
        (vec![left(false), left(true)], true),
        (Vec::new(), false),
    ] {
        let run = takes_over("before", &[Person]).to_vec();
        let history = history([before.clone(), run].concat());
        let during = failed(found(&[Unknown]));
        assert_eq!(
            starts_gates(&during, &history, Some(NEW)),
            starts,
            "{before:?}"
        );
        // What came after the run is theirs in any case.
        assert!(starts_gates(&failed(found(&[Person])), &history, Some(NEW)));
    }
}

#[test]
fn after_a_person_stopped_the_gates_only_what_came_later_starts_them_again() {
    for (trigger, by, starts) in [
        (Trigger::Interrupted, Unknown, false),
        (Trigger::Interrupted, Person, true),
        (Trigger::CheckNotStarted, Unknown, true),
        // Something in the run changed them, so it can have committed too.
        (Trigger::SettingsChanged, Unknown, false),
        (Trigger::SettingsChanged, Person, true),
    ] {
        let mut events = vec![left(true)];
        events.extend(takes_over("before", &[Person]));
        events.push(commit_recorded("before"));
        events.push(change(TaskState::Verifying, trigger));
        let task = failed(found(&[by]));
        let found = starts_gates(&task, &history(events), Some(NEW));
        assert_eq!(found, starts, "{trigger:?} {by:?}");
    }
    // The run had ended by itself before the stop was heeded, see `heed_stop`.
    for (trigger, is_stopped, starts) in [
        (Trigger::CheckFailed, false, true),
        (Trigger::CheckFailed, true, false),
        (Trigger::CommitFailed, true, false),
    ] {
        let end = StateChanged::new(TaskState::Verifying, trigger, "test".to_owned());
        let mut end = end.unwrap();
        if is_stopped && trigger == Trigger::CheckFailed {
            end.stop_by_user();
        } else if is_stopped {
            end.stopped_by = Some(StoppedBy::Person);
        }
        let mut events = vec![left(true)];
        events.extend(takes_over("before", &[Person]));
        events.extend([commit_recorded("before"), Event::StateChanged(end)]);
        let during = failed(found(&[Unknown]));
        assert_eq!(
            starts_gates(&during, &history(events), Some(NEW)),
            starts,
            "{trigger:?} {is_stopped}"
        );
    }
}

#[test]
fn whoever_decides_after_a_commit_was_found_begins_its_gates_too() {
    use Trigger::{AutoRetry, ConditionMet, Fix, Resume, Retry, Talk};

    let decides = |verdict| {
        let decision = Decision {
            by: Decider::User,
            commit: RECORDED.to_owned(),
            verdict,
        };
        Event::StateChanged(StateChanged::decided(TaskState::NeedsReview, decision).unwrap())
    };
    let rejects = decides(Verdict::Rejected {
        reason: "wrong".to_owned(),
    });
    let approves = decides(Verdict::Approved { reason: None });
    let is_found = |commit: &str| {
        let by_hand = ByHand {
            commit: commit.to_owned(),
            ..found(&[Person])
        };
        Event::CommitsFound(CommitsFound {
            by_hand: Some(Box::new(by_hand)),
            kept: Vec::new(),
            without_base: false,
        })
    };
    let task = failed(found(&[Person]));
    let starts = |events| starts_gates(&task, &history(events), Some(NEW));
    for act in [
        rejects.clone(),
        approves,
        change(TaskState::Failed, Fix),
        change(TaskState::Error, Retry),
        change(TaskState::Error, Resume),
        change(TaskState::Error, Talk),
    ] {
        assert!(!starts(vec![is_found(NEW), act.clone()]), "{act:?}");
        // They push after that, or something more than what was there then.
        assert!(starts(vec![act.clone(), is_found(NEW)]), "{act:?}");
        assert!(starts(vec![is_found("before"), act.clone()]), "{act:?}");
    }
    // Nook could not read the branch then, so what it finds next can have been there. Nothing that it
    // finds after that was.
    let unread = || {
        let mut act = rejects.clone();
        if let Event::StateChanged(change) = &mut act {
            change.branch_unread = true;
        }
        act
    };
    assert!(!starts(vec![unread(), is_found(NEW)]));
    assert!(!starts(vec![is_found(NEW), unread()]));
    assert!(starts(vec![unread(), is_found("before"), is_found(NEW)]));
    // Nook decides nothing for them.
    for trigger in [AutoRetry, ConditionMet] {
        let act = change(TaskState::Error, trigger);
        assert!(starts(vec![is_found(NEW), act]), "{trigger:?}");
    }
    // The start of a run that takes the commit over is no decision against it, whoever began it.
    let mut run = vec![is_found(NEW)];
    run.extend(takes_over(NEW, &[Person]));
    run.push(change(TaskState::Verifying, Trigger::CommitFailed));
    assert!(starts(run));
}

#[test]
fn a_commit_that_had_its_gates_or_that_nook_recorded_starts_nothing() {
    let task = failed(found(&[Person]));
    let recorded = commit_recorded;
    for (history, starts) in [
        (history(Vec::new()), true),
        (history(vec![recorded(NEW)]), false),
        (history(vec![recorded(NEW), recorded(RECORDED)]), false),
    ] {
        assert_eq!(starts_gates(&task, &history, Some(NEW)), starts);
    }
}

#[test]
fn a_run_that_ended_before_the_gates_does_not_use_the_push_up_unless_a_person_or_too_many_did() {
    use Trigger::{CommitFailed, DaemonCrashed, Interrupted, SettingsChanged};

    let task = failed(found(&[Person]));
    for (commit, trigger, runs, starts) in [
        (NEW, CommitFailed, 1, true),
        (NEW, CommitFailed, 2, true),
        (NEW, CommitFailed, 3, false),
        (NEW, CommitFailed, 4, false),
        (NEW, DaemonCrashed, 1, true),
        (NEW, Interrupted, 1, false),
        (NEW, SettingsChanged, 1, false),
        ("before", CommitFailed, 3, true),
        ("before", Interrupted, 1, true),
    ] {
        let history = ended_before_the_gates(commit, trigger, runs);
        let found = starts_gates(&task, &history, Some(NEW));
        assert_eq!(found, starts, "{commit} {trigger:?} {runs}");
    }
}

#[test]
fn only_a_passed_commit_that_is_on_github_and_not_known_there_is_followed() {
    let with = |commit: &str| {
        Some(PullRequest {
            commit: commit.to_owned(),
            ..sample_pull_request()
        })
    };
    let passed = |pull_request| Task {
        commit: Some(NEW.to_owned()),
        pull_request,
        ..task(TaskState::Passed)
    };
    let history = history(vec![commit_recorded(NEW)]);
    let lacks = passed(with("earlier"));
    for task in [&passed(None), &lacks] {
        assert_eq!(lacks_passed_commit(task), Some(NEW));
        for (on_remote, follows) in [(Some(NEW), Some(NEW)), (Some(RECORDED), None), (None, None)] {
            assert_eq!(to_follow(task, &history, on_remote), follows);
            assert_eq!(may_be_to_follow(task, on_remote), follows);
        }
    }
    for (state, commit, on_remote, follows, may) in [
        (PullRequestState::Open, NEW, None, true, true),
        (PullRequestState::Open, RECORDED, Some(NEW), true, true),
        (PullRequestState::Open, "other", Some(NEW), false, true),
        (PullRequestState::Closed, NEW, None, false, false),
        (PullRequestState::Merged, NEW, None, false, false),
    ] {
        let task = Task {
            pull_request_status: Some(status(state, commit)),
            ..lacks.clone()
        };
        let found = to_follow(&task, &history, on_remote);
        assert_eq!(found, follows.then_some(NEW), "{state:?} {commit}");
        let found = may_be_to_follow(&task, on_remote);
        assert_eq!(found, may.then_some(NEW), "{state:?} {commit}");
    }
    let failed = Task {
        state: TaskState::Failed,
        ..passed(None)
    };
    let without = Task {
        commit: None,
        ..passed(None)
    };
    for task in [passed(with(NEW)), failed, without] {
        assert_eq!(lacks_passed_commit(&task), None);
        assert_eq!(to_follow(&task, &history, Some(NEW)), None);
        assert_eq!(may_be_to_follow(&task, Some(NEW)), None);
    }
}
