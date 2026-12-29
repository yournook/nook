use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use strum::VariantArray as _;

use nook_test_support::TempHome;
use proptest::prelude::*;
use proptest::sample::select;

use super::{Trigger, allows, transitions};
use crate::Error;
use crate::event::{Decider, Decision, Event, StateChanged, TaskCreated, Verdict};
use crate::paths::NookDir;
use crate::store::EventStore;
use crate::task::StoppedBy;
use crate::task::TaskState::{
    self, Cleaned, Dropped, Error as Errored, Failed, Merged, NeedsReview, Passed, Preparing,
    Queued, Running, Verifying, Waiting,
};

/// The transition table of issue #8, row by row, with the crash recovery
/// rows of issue #12, the changed settings of issue #34, and the interruption of
/// every active state of issue #24, Needs review of issue #69, the recheck of
/// issue #79, the retry of issue #80, the drop of issue #104, the conversation of
/// issue #108, the merge of issue #111, the fix of issue #145, the waiting for other
/// tasks of issue #320, the update of issue #332, the fix of its conflicts of issue #427,
/// the runs that go on or start again without a new task, of issue #478, the recheck of a
/// Passed task to whose branch a person added commits, and the conflict that the agent solves before
/// the gates.
/// `docs/task-model.md#change-the-table` says what else changes with a row.
const TABLE: [(Option<TaskState>, Trigger, TaskState); 89] = [
    (Some(Verifying), Trigger::ConflictToSolve, Running),
    (Some(Running), Trigger::SolvingFailed, Verifying),
    (None, Trigger::Run, Preparing),
    (None, Trigger::RunAtLimit, Queued),
    (None, Trigger::RunWaiting, Waiting),
    (Some(Waiting), Trigger::DependenciesMet, Queued),
    (Some(Waiting), Trigger::Cancel, Cleaned),
    (Some(Waiting), Trigger::Drop, Dropped),
    (Some(Queued), Trigger::DependencyOpen, Waiting),
    (Some(Preparing), Trigger::ChangesConflict, Waiting),
    (Some(Queued), Trigger::SlotFreed, Preparing),
    (Some(Queued), Trigger::Cancel, Cleaned),
    (Some(Preparing), Trigger::PreparationSucceeded, Running),
    (Some(Preparing), Trigger::PreparationFailed, Errored),
    (Some(Running), Trigger::AgentSucceeded, Verifying),
    (Some(Running), Trigger::AgentFailed, Errored),
    (Some(Running), Trigger::AgentTimedOut, Errored),
    (Some(Running), Trigger::Interrupted, Errored),
    (Some(Verifying), Trigger::SettingsChanged, Errored),
    (Some(Verifying), Trigger::CommitFailed, Errored),
    (Some(Verifying), Trigger::ChecksPassed, Passed),
    (Some(Verifying), Trigger::CheckFailed, Failed),
    (Some(Verifying), Trigger::CheckNotStarted, Errored),
    (Some(Passed), Trigger::Clean, Cleaned),
    (Some(Failed), Trigger::Clean, Cleaned),
    (Some(Errored), Trigger::Clean, Cleaned),
    (Some(Preparing), Trigger::DaemonCrashed, Errored),
    (Some(Running), Trigger::DaemonCrashed, Errored),
    (Some(Verifying), Trigger::DaemonCrashed, Errored),
    (Some(Preparing), Trigger::Interrupted, Errored),
    (Some(Verifying), Trigger::Interrupted, Errored),
    (Some(Verifying), Trigger::SignalsFound, NeedsReview),
    (Some(NeedsReview), Trigger::Approve, Passed),
    (Some(NeedsReview), Trigger::Reject, Failed),
    (Some(NeedsReview), Trigger::Clean, Cleaned),
    (Some(NeedsReview), Trigger::Recheck, Verifying),
    (Some(Passed), Trigger::Recheck, Verifying),
    (Some(Failed), Trigger::Recheck, Verifying),
    (Some(Errored), Trigger::Recheck, Verifying),
    (Some(Failed), Trigger::Retry, Preparing),
    (Some(Errored), Trigger::Retry, Preparing),
    (Some(Failed), Trigger::RetryAtLimit, Queued),
    (Some(Errored), Trigger::RetryAtLimit, Queued),
    (Some(NeedsReview), Trigger::Talk, Running),
    (Some(Passed), Trigger::Talk, Running),
    (Some(Failed), Trigger::Talk, Running),
    (Some(Errored), Trigger::Talk, Running),
    (Some(Running), Trigger::NothingChanged, Passed),
    (Some(Queued), Trigger::Drop, Dropped),
    (Some(NeedsReview), Trigger::Drop, Dropped),
    (Some(Passed), Trigger::Drop, Dropped),
    (Some(Failed), Trigger::Drop, Dropped),
    (Some(Errored), Trigger::Drop, Dropped),
    (Some(Dropped), Trigger::Retry, Preparing),
    (Some(Dropped), Trigger::RetryAtLimit, Queued),
    (Some(NeedsReview), Trigger::Merge, Merged),
    (Some(Passed), Trigger::Merge, Merged),
    (Some(Failed), Trigger::Merge, Merged),
    (Some(NeedsReview), Trigger::Fix, Preparing),
    (Some(NeedsReview), Trigger::FixAtLimit, Queued),
    (Some(Passed), Trigger::Fix, Preparing),
    (Some(Passed), Trigger::FixAtLimit, Queued),
    (Some(Failed), Trigger::Fix, Preparing),
    (Some(Failed), Trigger::FixAtLimit, Queued),
    (Some(Running), Trigger::NothingFixed, Failed),
    (Some(NeedsReview), Trigger::Update, Verifying),
    (Some(Passed), Trigger::Update, Verifying),
    (Some(Failed), Trigger::Update, Verifying),
    (Some(Failed), Trigger::AutoRetry, Preparing),
    (Some(Failed), Trigger::AutoRetryAtLimit, Queued),
    (Some(Errored), Trigger::AutoRetry, Preparing),
    (Some(Errored), Trigger::AutoRetryAtLimit, Queued),
    (Some(NeedsReview), Trigger::Resume, Preparing),
    (Some(NeedsReview), Trigger::ResumeAtLimit, Queued),
    (Some(Passed), Trigger::Resume, Preparing),
    (Some(Passed), Trigger::ResumeAtLimit, Queued),
    (Some(Failed), Trigger::Resume, Preparing),
    (Some(Failed), Trigger::ResumeAtLimit, Queued),
    (Some(Errored), Trigger::Resume, Preparing),
    (Some(Errored), Trigger::ResumeAtLimit, Queued),
    (Some(Dropped), Trigger::Resume, Preparing),
    (Some(Dropped), Trigger::ResumeAtLimit, Queued),
    (Some(Queued), Trigger::ConditionMet, Preparing),
    (Some(Errored), Trigger::ConditionMet, Preparing),
    (Some(Errored), Trigger::ConditionMetAtLimit, Queued),
    (Some(Queued), Trigger::ResourcesLow, Queued),
    (Some(Verifying), Trigger::ChecksRestarted, Verifying),
    (Some(Preparing), Trigger::ConversationGone, Failed),
    (Some(Running), Trigger::ConversationGone, Failed),
];

fn table_row(from: Option<TaskState>, trigger: Trigger) -> Option<TaskState> {
    TABLE
        .iter()
        .find(|row| row.0 == from && row.1 == trigger)
        .map(|row| row.2)
}

/// Applies `trigger` through the public constructors.
fn apply(from: Option<TaskState>, trigger: Trigger) -> Result<TaskState, Error> {
    let reason = "because".to_owned();
    match from {
        None => TaskCreated::new(trigger, "b".to_owned(), PathBuf::from("/w"), reason)
            .map(|created| created.state),
        Some(from) => StateChanged::new(from, trigger, reason).map(|change| change.to),
    }
}

fn origins() -> impl Iterator<Item = Option<TaskState>> {
    std::iter::once(None).chain(TaskState::VARIANTS.iter().copied().map(Some))
}

#[test]
fn a_state_allows_what_the_table_has_a_row_for() {
    for &from in TaskState::VARIANTS {
        for &trigger in Trigger::VARIANTS {
            let has_row = table_row(Some(from), trigger).is_some();
            assert_eq!(allows(from, trigger), has_row, "{from} {trigger}");
        }
    }
}

#[test]
fn every_row_of_the_table_is_accepted() {
    for (from, trigger, to) in TABLE {
        assert_eq!(apply(from, trigger).unwrap(), to, "{from:?} on {trigger}");
    }
}

#[test]
fn every_pair_outside_the_table_is_rejected_naming_state_and_trigger() {
    let mut rejected = 0;
    for from in origins() {
        for &trigger in Trigger::VARIANTS {
            if table_row(from, trigger).is_some() {
                continue;
            }
            rejected += 1;
            let error = apply(from, trigger).unwrap_err();
            let task = from.map_or("a new task".to_owned(), |from| format!("a {from} task"));
            assert_eq!(
                error.to_string(),
                format!("{task} cannot take the trigger {trigger}")
            );
        }
    }
    assert_eq!(
        rejected,
        origins().count() * Trigger::VARIANTS.len() - TABLE.len()
    );
}

/// The entries of the table in `formal/` that the code does not have yet, because a later
/// issue adds them. An entry that the code has does not belong here.
const OPEN: [&str; 0] = [];

/// What is different between the lines of the two tables and is not named in `open`, and
/// what is named there without being open. A line that refuses a trigger is open if `open`
/// has the state or the trigger in it that the code does not know.
fn differences(in_lean: &str, in_rust: &str, open: &[&str]) -> Vec<String> {
    let lean: BTreeSet<&str> = in_lean.lines().collect();
    let rust: BTreeSet<&str> = in_rust.lines().collect();
    let open_names: HashSet<&str> = open.iter().flat_map(|line| line.split(' ')).collect();
    let known: HashSet<&str> = rust.iter().flat_map(|line| line.split(' ')).collect();
    let is_open = |line: &str| {
        if !line.ends_with(" -") {
            return open.contains(&line);
        }
        let names = line.split(' ').filter(|name| !known.contains(name));
        let unknown: Vec<&str> = names.collect();
        !unknown.is_empty() && unknown.iter().all(|name| open_names.contains(name))
    };
    let missing = lean.difference(&rust).filter(|line| !is_open(line));
    let added = rust.difference(&lean);
    let not_open = { open.iter() }.filter(|line| !lean.contains(*line) || rust.contains(*line));
    missing
        .map(|line| format!("only in Lean: {line}"))
        .chain(added.map(|line| format!("only in Rust: {line}")))
        .chain(not_open.map(|line| format!("not open: {line}")))
        .collect()
}

#[test]
fn an_entry_that_only_one_table_has_is_found_unless_it_is_named_as_open() {
    let rust = "new run queued\nnew drop -\nqueued run -\nqueued drop dropped";
    let lean = "new run queued\nnew drop -\nqueued run -\nqueued drop dropped\n\
                waiting run -\nwaiting drop dropped\nnew wait waiting\nqueued wait -";
    let open = ["waiting drop dropped", "new wait waiting"];
    let none: [&str; 0] = [];
    assert_eq!(differences(lean, rust, &open), none);
    assert_eq!(differences(rust, rust, &[]), none);

    assert_eq!(
        differences(lean, rust, &open[..1]),
        [
            "only in Lean: new wait waiting",
            "only in Lean: queued wait -"
        ]
    );
    assert_eq!(
        differences(rust, rust, &["queued drop dropped"]),
        ["not open: queued drop dropped"]
    );
    assert_eq!(
        differences(rust, rust, &["new wait waiting"]),
        ["not open: new wait waiting"]
    );
    let other = rust.replace("new drop -", "new drop dropped");
    assert_eq!(
        differences(lean, &other, &open),
        ["only in Lean: new drop -", "only in Rust: new drop dropped"]
    );
}

/// The rules of a task are proved about the table in `formal/`, which Lean writes into
/// this file. A line there is a state, a trigger, and the next state.
#[test]
fn the_table_is_the_one_that_the_proofs_are_about() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../formal/table.txt");
    let in_lean = std::fs::read_to_string(file).unwrap();
    let in_rust: Vec<String> = origins()
        .flat_map(|from| {
            Trigger::VARIANTS
                .iter()
                .map(move |&trigger| (from, trigger))
        })
        .map(|(from, trigger)| {
            let start = from.map_or("new", TaskState::as_str);
            let to = apply(from, trigger).map_or("-", TaskState::as_str);
            format!("{start} {trigger} {to}")
        })
        .collect();
    let differences = differences(&in_lean, &in_rust.join("\n"), &OPEN);
    assert!(
        differences.is_empty(),
        "{differences:#?}\ndocs/task-model.md#change-the-table says how to change both"
    );
}

#[test]
fn a_task_starts_only_in_waiting_queued_or_preparing() {
    let starts: HashSet<TaskState> = Trigger::VARIANTS
        .iter()
        .filter_map(|&trigger| apply(None, trigger).ok())
        .collect();
    for &state in TaskState::VARIANTS {
        assert_eq!(
            starts.contains(&state),
            matches!(state, Waiting | Queued | Preparing),
            "{state} as an initial state"
        );
    }
}

#[test]
fn only_a_new_reason_to_wait_and_checks_that_run_again_leave_the_state_as_it_is() {
    let stays: Vec<(TaskState, Trigger)> = { transitions() }
        .filter(|&(from, _, to)| from == Some(to))
        .map(|(_, trigger, to)| (to, trigger))
        .collect();
    assert_eq!(
        stays,
        [
            (Queued, Trigger::ResourcesLow),
            (Verifying, Trigger::ChecksRestarted)
        ]
    );
}

#[test]
fn a_change_says_whether_the_user_resumed_the_task_with_it() {
    for (from, trigger, _) in transitions() {
        let Some(from) = from else { continue };
        let change = StateChanged::new(from, trigger, "r".to_owned()).unwrap();
        let resumes = [Trigger::Resume, Trigger::ResumeAtLimit].contains(&trigger);
        assert_eq!(change.resumes, resumes, "{from} on {trigger}");
        assert!(!StateChanged::back_to(change).resumes, "{from} {trigger}");
    }
}

#[test]
fn a_task_that_is_brought_back_was_stopped_by_the_same_and_an_older_nook_did_not_say_by_what() {
    let failed = Trigger::CommitFailed;
    let change = StateChanged::new(Verifying, failed, "r".to_owned()).unwrap();
    assert_eq!(change.stopped_by, Some(StoppedBy::Commit));
    let mut stored = serde_json::to_value(&change).unwrap();
    let back = StateChanged::back_to(change);
    assert_eq!(back.stopped_by, Some(StoppedBy::Commit));
    stored
        .as_object_mut()
        .unwrap()
        .remove("stopped_by")
        .unwrap();
    let older: StateChanged = serde_json::from_value(stored).unwrap();
    assert_eq!(older.stopped_by, None);
}

#[test]
fn a_blank_reason_is_rejected() {
    for reason in ["", "  \n"] {
        let error =
            StateChanged::new(Running, Trigger::AgentSucceeded, reason.to_owned()).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "the trigger {} for a running task needs a reason",
                Trigger::AgentSucceeded
            )
        );
        let error = TaskCreated::new(
            Trigger::Run,
            "b".to_owned(),
            PathBuf::from("/w"),
            reason.to_owned(),
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("the trigger {} for a new task needs a reason", Trigger::Run)
        );
    }
}

fn decision(verdict: Verdict) -> Decision {
    Decision {
        by: Decider::User,
        commit: "c0ffee".to_owned(),
        verdict,
    }
}

#[test]
fn a_decision_moves_a_task_that_needs_review_and_is_recorded_with_it() {
    let approved = Verdict::Approved { reason: None };
    let change = StateChanged::decided(NeedsReview, decision(approved.clone())).unwrap();
    assert_eq!((change.from, change.to), (NeedsReview, Passed));
    assert_eq!(change.reason, "approved by the user");
    assert_eq!(change.decision, Some(decision(approved)));

    let approved = Verdict::Approved {
        reason: Some("fine".to_owned()),
    };
    let change = StateChanged::decided(NeedsReview, decision(approved)).unwrap();
    assert_eq!(change.reason, "fine");

    let rejected = Verdict::Rejected {
        reason: "wrong".to_owned(),
    };
    let change = StateChanged::decided(NeedsReview, decision(rejected)).unwrap();
    assert_eq!((change.from, change.to), (NeedsReview, Failed));
    assert_eq!(change.reason, "wrong");
}

#[test]
fn a_decision_needs_a_task_that_needs_review_and_a_reason_that_says_something() {
    let rejected = |reason: &str| {
        decision(Verdict::Rejected {
            reason: reason.to_owned(),
        })
    };
    let error = StateChanged::decided(Passed, rejected("wrong")).unwrap_err();
    assert_eq!(
        error.to_string(),
        "a passed task cannot take the trigger reject"
    );
    let error = StateChanged::decided(NeedsReview, rejected(" ")).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("the trigger reject for a {NeedsReview} task needs a reason")
    );
    let blank = Verdict::Approved {
        reason: Some(" ".to_owned()),
    };
    let error = StateChanged::decided(NeedsReview, decision(blank)).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("the trigger approve for a {NeedsReview} task needs a reason")
    );
}

#[test]
fn the_store_records_the_reason_of_every_transition() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let mut store = EventStore::create(&nook, &"app".parse().unwrap()).unwrap();
    let task = store
        .create_task(|id| {
            TaskCreated::new(
                Trigger::RunAtLimit,
                format!("nook/{id}"),
                PathBuf::from(format!("/n/worktrees/app/nook-{id}")),
                "two tasks are running".to_owned(),
            )
            .unwrap()
        })
        .unwrap();
    let steps = [
        (Trigger::SlotFreed, "task 1 finished"),
        (Trigger::PreparationSucceeded, "setup exited with 0"),
        (Trigger::AgentSucceeded, "agent exited with 0"),
        (Trigger::CheckFailed, "check test exited with 1"),
        (Trigger::Clean, "removed by nook clean"),
    ];
    let mut state = task.state;
    for (trigger, reason) in steps {
        let change = StateChanged::new(state, trigger, reason.to_owned()).unwrap();
        state = store.change_state(task.id, change).unwrap().state;
    }
    assert_eq!(state, Cleaned);

    let recorded: Vec<(TaskState, TaskState, String)> = store
        .events(task.id)
        .unwrap()
        .into_iter()
        .filter_map(|recorded| match recorded.event {
            Event::StateChanged(change) => Some((change.from, change.to, change.reason)),
            _ => None,
        })
        .collect();
    let expected: Vec<(TaskState, TaskState, String)> = [
        (Queued, Preparing, "task 1 finished"),
        (Preparing, Running, "setup exited with 0"),
        (Running, Verifying, "agent exited with 0"),
        (Verifying, Failed, "check test exited with 1"),
        (Failed, Cleaned, "removed by nook clean"),
    ]
    .into_iter()
    .map(|(from, to, reason)| (from, to, reason.to_owned()))
    .collect();
    assert_eq!(recorded, expected);
}

proptest! {
    #[test]
    fn random_triggers_follow_the_table(
        start in select(vec![Trigger::Run, Trigger::RunAtLimit, Trigger::RunWaiting]),
        triggers in prop::collection::vec(select(Trigger::VARIANTS.to_vec()), 0..40),
    ) {
        let mut state = apply(None, start).unwrap();
        for trigger in triggers {
            match apply(Some(state), trigger) {
                Ok(to) => {
                    prop_assert_eq!(Some(to), table_row(Some(state), trigger));
                    state = to;
                }
                Err(error) => {
                    prop_assert_eq!(table_row(Some(state), trigger), None);
                    prop_assert_eq!(
                        error.to_string(),
                        format!("a {state} task cannot take the trigger {trigger}")
                    );
                }
            }
        }
    }
}

#[test]
fn only_what_the_user_did_is_by_the_user() {
    let by_user = |from, trigger| {
        let change = StateChanged::new(from, trigger, "r".to_owned()).unwrap();
        change.is_by_user(true)
    };
    assert!(by_user(Running, Trigger::Interrupted));
    assert!(by_user(Verifying, Trigger::Interrupted));
    assert!(by_user(Running, Trigger::NothingChanged));
    let unchanged = StateChanged::new(Running, Trigger::NothingChanged, "r".to_owned());
    assert!(!unchanged.unwrap().is_by_user(false), "a fix did nothing");
    assert!(!by_user(Running, Trigger::AgentFailed));
    assert!(!by_user(Running, Trigger::AgentSucceeded));
    assert!(!by_user(Verifying, Trigger::ChecksPassed));
    assert!(!by_user(Verifying, Trigger::CheckFailed));

    let rejected = Decision {
        by: Decider::User,
        commit: "c0ffee".to_owned(),
        verdict: Verdict::Rejected {
            reason: "no".to_owned(),
        },
    };
    let change = StateChanged::decided(NeedsReview, rejected).unwrap();
    assert!(change.is_by_user(false));
}
