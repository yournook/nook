use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use strum::VariantArray as _;

use super::{Trigger, transitions};
use crate::Error;
use crate::event::{Decider, Decision, StateChanged, TaskCreated, Verdict};
use crate::task::StoppedBy;
use crate::task::TaskState::{self, Failed, NeedsReview, Passed, Running, Verifying};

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
