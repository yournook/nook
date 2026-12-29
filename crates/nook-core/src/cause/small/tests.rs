//! What Nook offers a lead. They protect `docs/lead.md#small-things`.

use std::path::Path;

use strum::VariantArray as _;

use super::*;
use crate::by_hand::samples::sample_by_hand;
use crate::cause::Cause;
use crate::config::Failure;
use crate::earlier::event::samples::sample_base_conflict;
use crate::event::{Event, HeardOfRefs, RefChange, RefsChanged, Retry, StateChanged};
use crate::lead::event::samples::sample_acted;
use crate::pull_request::event::samples::sample_status;
use crate::pull_request::{PullRequestCheckOutcome, PullRequestStatus};
use crate::status::outline;
use crate::store::fixture::{created, recorded};
use crate::task::TaskState;
use crate::transition::Trigger;

/// What needs a person because of these causes, with everything that a lead could do about it.
fn needs(kinds: &[CauseKind]) -> NeedsYou {
    NeedsYou {
        causes: kinds.iter().map(|kind| Cause::new(*kind, None)).collect(),
        actions: actions(&[ActionKind::Retry, ActionKind::Fix, ActionKind::Update]),
    }
}

fn actions(kinds: &[ActionKind]) -> Vec<Action> {
    let action = |kind: &ActionKind| Action {
        kind: *kind,
        command: None,
        does: String::new(),
        goes_on: true,
    };
    kinds.iter().map(action).collect()
}

/// Everything else is for the person. The compiler asks for a new cause, and this for its place here.
#[test]
fn only_these_causes_are_small() {
    let small = CauseKind::VARIANTS.iter();
    let small: Vec<_> = small
        .filter_map(|kind| Some((*kind, kind.small_step()?)))
        .collect();
    let expected = [
        (CauseKind::GateFailed, SmallStep::Fix),
        (CauseKind::PreparationFailed, SmallStep::Retry),
        (CauseKind::AgentFailed, SmallStep::Retry),
        (CauseKind::DaemonStopped, SmallStep::Retry),
        (CauseKind::EarlierChanged, SmallStep::Update),
    ];
    assert_eq!(small.len(), expected.len(), "{small:?}");
    for it in expected {
        assert!(small.contains(&it), "{it:?}");
    }
}

#[test]
fn a_step_is_offered_only_if_it_helps_with_every_cause() {
    use CauseKind::{AgentFailed, CiFailed, DaemonStopped, EarlierChanged, GateFailed, Review};
    let is_offered = |kinds: &[CauseKind]| offered(&needs(kinds), Facts::default());
    assert_eq!(is_offered(&[GateFailed]), Ok(SmallStep::Fix));
    assert_eq!(is_offered(&[EarlierChanged]), Ok(SmallStep::Update));
    assert_eq!(
        is_offered(&[AgentFailed, DaemonStopped]),
        Ok(SmallStep::Retry)
    );
    for (kinds, why) in [
        (&[Review][..], Review),
        (&[GateFailed, CiFailed], CiFailed),
        (&[CiFailed, GateFailed], CiFailed),
        // Each is small, but one step does not help with both.
        (&[GateFailed, EarlierChanged], EarlierChanged),
    ] {
        let refused = is_offered(kinds).unwrap_err();
        let expected = format!("only a person decides about this: {}", why.text());
        assert_eq!(refused, expected, "{kinds:?}");
    }
    assert_eq!(is_offered(&[]).unwrap_err(), "nothing is wrong with it");
}

/// What changes one of the facts.
type Set = fn(&mut Facts);

#[test]
fn a_fact_about_the_task_leaves_it_to_the_person() {
    let all = [
        (CauseKind::AgentFailed, SmallStep::Retry),
        (CauseKind::GateFailed, SmallStep::Fix),
        (CauseKind::EarlierChanged, SmallStep::Update),
    ];
    let cases: [(Set, &str, &[SmallStep]); 8] = [
        (
            |it| it.is_unclear = true,
            "Nook starts no other run by itself",
            &[SmallStep::Retry, SmallStep::Fix],
        ),
        (
            |it| it.has_signals = true,
            "has to look at it in any case",
            &[SmallStep::Retry, SmallStep::Fix],
        ),
        (
            |it| it.had = 2,
            "never do a third time",
            &[SmallStep::Retry, SmallStep::Fix, SmallStep::Update],
        ),
        (
            |it| it.by_hand = true,
            "a person has made commits",
            &[SmallStep::Retry, SmallStep::Fix, SmallStep::Update],
        ),
        (
            |it| it.changed_settings = true,
            "a protected setting of Git",
            &[SmallStep::Retry, SmallStep::Fix, SmallStep::Update],
        ),
        (
            |it| it.talks = true,
            "a conversation with the person",
            &[SmallStep::Retry, SmallStep::Fix],
        ),
        (
            |it| it.retries_stopped = true,
            "stopped the automatic retries",
            &[SmallStep::Retry, SmallStep::Fix],
        ),
        (
            |it| it.has_other_faults = true,
            "something else than a gate",
            &[SmallStep::Fix],
        ),
    ];
    for (set, why, refuses) in cases {
        let mut facts = Facts {
            had: 1,
            ..Facts::default()
        };
        set(&mut facts);
        for (kind, step) in all {
            let is = offered(&needs(&[kind]), facts);
            if refuses.contains(&step) {
                let refused = is.unwrap_err();
                assert!(refused.contains(why), "{step:?}: {refused}");
            } else {
                assert_eq!(is, Ok(step), "{why}");
            }
        }
    }
}

/// The task after these changes, each with what Nook records about the end of a run, and what decides
/// about a lead.
fn facts(changes: &[(Trigger, Option<Failure>)], talks: bool) -> Facts {
    let mut events = vec![Event::TaskCreated(created("nook/1"))];
    let task = |events: &[Event]| {
        let events = recorded(events.to_vec());
        events.iter().fold(None, Task::after).unwrap()
    };
    for (trigger, failure) in changes {
        let change = StateChanged::new(task(&events).state, *trigger, "why".to_owned()).unwrap();
        let mut change = change.with_failure(*failure);
        if change.from.is_finished() {
            change = change.with_retry(Retry {
                prompt: None,
                agent: "fake".to_owned(),
                interactive: talks,
                fix: Vec::new(),
            });
        }
        events.push(Event::StateChanged(change));
    }
    after(events)
}

/// What the task says after `events`.
fn after(events: Vec<Event>) -> Facts {
    let events = recorded(events);
    let task = events.iter().fold(None, Task::after).unwrap();
    let details = outline(
        task.clone(),
        Path::new("/none"),
        History::read(events.clone()),
    );
    Facts::of(&task, &History::read(events), &details)
}

/// A task whose gate failed, after `before`.
fn gate_failed(before: Vec<Event>) -> Vec<Event> {
    let mut events = vec![Event::TaskCreated(created("nook/1"))];
    for (from, trigger) in [
        (TaskState::Preparing, Trigger::PreparationSucceeded),
        (TaskState::Running, Trigger::AgentSucceeded),
    ] {
        let change = StateChanged::new(from, trigger, "why".to_owned());
        events.push(Event::StateChanged(change.unwrap()));
    }
    events.extend(before);
    let failed = StateChanged::new(
        TaskState::Verifying,
        Trigger::CheckFailed,
        "lint failed".to_owned(),
    );
    events.push(Event::StateChanged(failed.unwrap()));
    events
}

/// The person sees only the gate that failed, and the rest would be done along with it.
#[test]
fn what_else_happened_to_a_task_whose_gate_failed_is_known() {
    let is = |before| {
        let facts = after(gate_failed(before));
        [
            facts.by_hand,
            facts.changed_settings,
            facts.has_other_faults,
        ]
    };
    assert_eq!(is(vec![]), [false; 3]);
    let taken = Event::CommitsTaken(Box::new(sample_by_hand()));
    assert_eq!(is(vec![taken]), [true, false, false]);
    let settings = Event::RefsChanged(RefsChanged {
        changes: vec![RefChange {
            name: "core.hooksPath".to_owned(),
            old: None,
            new: Some("/elsewhere".to_owned()),
        }],
        pulled: Vec::new(),
        heard: HeardOfRefs::NoChange,
    });
    assert_eq!(is(vec![settings]), [false, true, false]);
    let conflict = Event::UpdateConflicted(Box::new(sample_base_conflict()));
    assert_eq!(is(vec![conflict]), [false, false, true]);
}

/// Nook records a failure only if another run may follow by itself: not while a process may still run,
/// nor if it could not compare the settings of Git.
#[test]
fn an_end_after_which_nook_starts_nothing_by_itself_is_unclear() {
    let ready = (Trigger::PreparationSucceeded, None);
    let failed = Some(Failure::Agent);
    for (end, is_unclear) in [
        ((Trigger::AgentFailed, failed), false),
        ((Trigger::AgentFailed, None), true),
        ((Trigger::DaemonCrashed, failed), false),
        ((Trigger::DaemonCrashed, None), true),
    ] {
        let facts = facts(&[ready, end], false);
        assert_eq!(facts.is_unclear, is_unclear, "{end:?}");
        assert!(!facts.talks);
    }
    // No agent ran, so it left nothing.
    let setup = facts(&[(Trigger::PreparationFailed, None)], false);
    assert!(!setup.is_unclear);
}

/// The state says only that the gate failed.
#[test]
fn a_task_that_the_person_stopped_after_a_gate_had_failed_is_for_them() {
    let ready = StateChanged::new(
        TaskState::Preparing,
        Trigger::PreparationSucceeded,
        "ready".to_owned(),
    );
    let done = StateChanged::new(
        TaskState::Running,
        Trigger::AgentSucceeded,
        "done".to_owned(),
    );
    let failed = StateChanged::new(
        TaskState::Verifying,
        Trigger::CheckFailed,
        "lint failed".to_owned(),
    );
    for stopped in [false, true] {
        let mut end = failed.as_ref().unwrap().clone();
        if stopped {
            end.stop_by_user();
        }
        let changes = [ready.as_ref().unwrap(), done.as_ref().unwrap(), &end];
        let mut events = vec![Event::TaskCreated(created("nook/1"))];
        events.extend(changes.map(|it| Event::StateChanged(it.clone())));
        let all = recorded(events.clone());
        let task = all.iter().fold(None, Task::after);
        assert_eq!(task.unwrap().stopped_by, None);
        assert_eq!(after(events).is_unclear, stopped);
    }
}

/// The task was made to work alone.
#[test]
fn a_task_is_a_conversation_while_the_person_was_the_last_to_talk() {
    let stopped = [
        (Trigger::PreparationSucceeded, None),
        (Trigger::AgentFailed, Some(Failure::Agent)),
    ];
    let talked = [&stopped[..], &[(Trigger::Talk, None), stopped[1]]].concat();
    assert!(facts(&talked, true).talks);
    let alone = [&stopped[..], &[(Trigger::Retry, None)], &stopped].concat();
    assert!(!facts(&alone, false).talks);
}

/// The same words can be about another job. Protects `docs/lead.md#small-things`.
#[test]
fn what_a_lead_found_out_is_over_once_something_else_is_wrong_on_github() {
    let observed = |change: fn(&mut PullRequestStatus)| {
        let mut status = sample_status();
        change(&mut status);
        Event::PullRequestObserved(Box::new(status))
    };
    let as_before = || observed(|_| {});
    let left = Event::LeadActed(Box::new(sample_acted(None, 1)));
    let is_there = |events: &[Event]| {
        let start = [
            Event::TaskCreated(created("nook/1")),
            as_before(),
            left.clone(),
        ];
        let history = History::read(recorded([&start[..], events].concat()));
        history.left_by_lead.is_some()
    };
    assert!(is_there(&[]));
    // Something else about it changed.
    assert!(is_there(&[observed(|it| it.is_draft = true), as_before()]));
    assert!(is_there(&[observed(|it| it.checks[0].job = Some(9))]));
    assert!(is_there(&[observed(|it| it.reviews.truncate(1))]));
    let changes: [fn(&mut PullRequestStatus); 5] = [
        |it| it.checks[0].outcome = PullRequestCheckOutcome::CutOff,
        |it| it.checks[1].job = Some(9),
        |it| it.checks[1].url = None,
        |it| it.reviews[0].id = "PRR_9".to_owned(),
        |it| it.checks[0].outcome = PullRequestCheckOutcome::Failed,
    ];
    for change in changes {
        assert!(!is_there(&[observed(change)]));
    }
}

/// Such as with settings that cannot be read, or a full disk.
#[test]
fn a_step_that_nook_refuses_is_not_offered() {
    for (kind, step) in [
        (CauseKind::AgentFailed, ActionKind::Retry),
        (CauseKind::GateFailed, ActionKind::Fix),
        (CauseKind::EarlierChanged, ActionKind::Update),
    ] {
        let mut needs = needs(&[kind]);
        needs.actions.retain(|it| it.kind != step);
        let refused = offered(&needs, Facts::default()).unwrap_err();
        let name = kind.small_step().unwrap().name();
        assert_eq!(
            refused,
            format!("`{name}` would help, but Nook refuses that now")
        );
    }
}
