use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::{Duration, SystemTime};

use nook_protocol::activity::Activity;
use nook_protocol::cause::{Action, ActionKind, CauseKind, NeedsYou, Place};
use nook_protocol::event::HoldBy;
use nook_protocol::protocol::Response;
use nook_protocol::protocol::samples::status::{all, sample_task};
use nook_protocol::pull_request::merger::samples::{
    sample_hold, sample_hold_of_gate, sample_task_to_merge,
};
use nook_protocol::status::TaskDetails;
use nook_protocol::task::samples::task;
use nook_protocol::task::{Task, TaskState, Tried};
use nook_words::{Language, with_language};

use super::{Evidence, Lead, Reading, Review, Seen, has_news, is_current};
use crate::action::Do;
use crate::card::{Now, TimeZone};
use crate::diff::Patch;
use crate::notes::{Notes, Side};
use crate::snapshot::{MachineId, ProjectKey, TaskKey};

/// A task of run 2 with a signal of every kind of subject.
fn needs_review() -> (Task, TaskDetails) {
    let mut details = all()
        .responses
        .into_iter()
        .find_map(|response| match response {
            Response::TaskDetails(details) => Some(*details),
            _ => None,
        })
        .unwrap();
    let mut now = task(TaskState::NeedsReview);
    (now.id, now.runs, now.reason) = (sample_task().id, 2, "a signal".to_owned());
    now.commit.clone_from(&details.commit);
    let action = |kind, goes_on| Action {
        kind,
        command: None,
        does: "does it".to_owned(),
        goes_on,
    };
    details.task.state = TaskState::NeedsReview;
    details.task.needs_you = Some(Box::new(NeedsYou {
        causes: now.causes(),
        actions: vec![
            action(ActionKind::Approve, true),
            action(ActionKind::Reject, true),
            action(ActionKind::Drop, false),
        ],
    }));
    (now, details)
}

fn key(task: &Task) -> TaskKey {
    let project = ProjectKey {
        machine: MachineId::this_computer(),
        project: "app".parse().unwrap(),
    };
    project.task(task.id)
}

#[test]
fn each_signal_is_a_reason_with_what_shows_it() {
    let (task, details) = needs_review();
    assert!(is_current(&task, &details));
    let review = Review::of(&task, &details);

    assert_eq!(review.reasons.len(), details.signals.len());
    let titles = review.reasons.iter().map(|it| it.evidence[0].title());
    let expected = [
        "Why",
        "src/lib.rs:12",
        "src/lib.rs",
        "Moved tests",
        "Log of test",
        "refs/heads/main",
        "Changed branches and tags",
    ];
    assert_eq!(titles.take(expected.len()).collect::<Vec<_>>(), expected);
    assert!(matches!(
        &review.reasons[4].evidence[0],
        Evidence::Log { step, .. } if step == "check-1"
    ));
    assert_eq!(review.reasons[0].title, "Nothing changed");
}

#[test]
fn the_button_goes_through_the_reasons_and_then_decides() {
    let (task, details) = needs_review();
    let review = Review::of(&task, &details);
    let (key, mut seen, notes) = (key(&task), Seen::default(), Notes::default());
    let count = review.reasons.len();

    // From the third one to the end, and then to those that were left out.
    let mut at = 2;
    for left in (0..count).rev() {
        seen.note(&key, &review, &review.reasons[at]);
        let lead = review.lead(Some(at), &notes, |it| seen.has(&key, &review, it));
        match lead.unwrap() {
            Lead::Next { reason } => {
                assert_eq!(reason, (at + 1) % count);
                at = reason;
            }
            Lead::Do(step) => {
                assert_eq!((left, step.by), (0, Some(Do::Approve)));
                assert_eq!(step.name, format!("Approve all {count}"));
            }
            Lead::Reject { .. } => panic!("there is no note"),
        }
    }
    assert_eq!(seen.left(&key, &review), 0);
}

#[test]
fn a_note_on_a_line_makes_it_a_rejection() {
    let (task, details) = needs_review();
    let review = Review::of(&task, &details);
    let mut notes = Notes::default();
    notes.write("src/lib.rs", (Side::New, 12), "Why?");
    let lead = review.lead(None, &notes, |_| false).unwrap();
    assert_eq!(lead, Lead::Reject { notes: 1 });
    assert_eq!(lead.name(), "Reject with 1 note");
}

#[test]
fn what_was_seen_counts_for_its_run_and_commit_only() {
    let (task, mut details) = needs_review();
    let review = Review::of(&task, &details);
    let (key, reason) = (key(&task), &review.reasons[0]);
    let mut seen = Seen::default();
    assert!(seen.note(&key, &review, reason));
    assert!(!seen.note(&key, &review, reason));

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("new/seen.json");
    assert_eq!(Seen::read(&file), Seen::default());
    seen.write(&file).unwrap();
    assert_eq!(Seen::read(&file), seen);
    let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
    let modes = (mode(file.parent().unwrap()), mode(&file));
    assert_eq!(modes, (0o700, 0o600));
    std::fs::write(&file, "broken").unwrap();
    assert_eq!(Seen::read(&file), Seen::default());

    details.commit = Some("another".to_owned());
    let next = Review::of(&task, &details);
    assert!(!seen.has(&key, &next, reason));
    assert!(seen.note(&key, &next, reason));
    assert!(!seen.has(&key, &review, reason));
}

#[test]
fn details_from_before_offer_nothing_that_the_daemon_would_refuse() {
    let (mut task, details) = needs_review();
    let before = task.clone();
    (task.state, task.runs) = (TaskState::Running, 3);
    assert!(has_news(&before, &task));
    assert!(!is_current(&task, &details));
    let review = Review::of(&task, &details);
    assert!(review.has(Do::Stop));
    assert!(!review.has(Do::Approve));
}

/// Otherwise the details would be read again each time that the agent prints something.
#[test]
fn what_the_agent_does_now_is_no_news() {
    let before = task(TaskState::Running);
    let mut now = before.clone();
    now.activity = Some(Activity {
        last_output: Some(std::time::UNIX_EPOCH),
        last_operation: None,
        waits_for_user: false,
    });
    assert!(!has_news(&before, &now));
}

#[test]
fn an_agent_that_got_its_answer_is_news() {
    let waits = |waits_for_user| {
        let mut task = task(TaskState::Running);
        task.activity = Some(Activity {
            last_output: None,
            last_operation: None,
            waits_for_user,
        });
        task
    };
    assert!(has_news(&waits(false), &waits(true)));
    assert!(has_news(&waits(true), &waits(false)));
}

#[test]
fn a_cause_shows_first_what_can_be_shown() {
    let (task, mut details) = needs_review();
    let needs_you = details.task.needs_you.as_mut().unwrap();
    needs_you.causes.truncate(1);
    let cause = &mut needs_you.causes[0];
    cause.kind = CauseKind::GateFailed;
    cause.look_at = vec![
        Place::Page {
            url: "https://example.com/x".to_owned(),
        },
        Place::Page {
            url: "https://github.com/a/b/pull/1".to_owned(),
        },
        Place::Diff,
    ];
    let review = Review::of(&task, &details);
    let evidence = &review.reasons[0].evidence;
    assert_eq!(evidence[0], Evidence::Changes);
    // A page that is not on GitHub is only a text.
    assert!(matches!(&evidence[1], Evidence::Text { text, .. } if text.contains("example.com")));
    assert!(matches!(&evidence[2], Evidence::Page { .. }));
}

#[test]
fn why_it_stopped_says_what_did_not_help() {
    let (_, mut details) = needs_review();
    let now = Now {
        at: SystemTime::now(),
        zone: &TimeZone::UTC,
    };
    let task = Task {
        id: details.task.id,
        reason: "the agent changed nothing".to_owned(),
        tried: Some(Tried::NothingChanged),
        state_since: now.at - Duration::from_mins(2),
        ..task(TaskState::Failed)
    };
    details.task.needs_you.as_mut().unwrap().causes = task.causes();
    let reasons = Review::of(&task, &details).reasons;
    assert_eq!(
        reasons[0].says.as_deref(),
        Some("The agent changed nothing")
    );
    let says = |at: usize| reasons[at].says_now(&task, now);
    assert_eq!(says(0).unwrap(), "The agent changed nothing, 2m ago");
    let in_german = with_language(Language::German, || says(0).unwrap());
    assert_eq!(in_german, "Der Agent hat nichts geändert, vor 2 Min.");
    let other = Task {
        reason: "another one".to_owned(),
        ..task.clone()
    };
    assert_eq!(reasons[0].says_now(&other, now), reasons[0].says);
}

/// The detail of the cause is in the English of the daemon.
#[test]
fn a_merge_that_is_up_to_the_person_says_why_in_their_language() {
    let (_, mut details) = needs_review();
    let task = sample_task_to_merge([sample_hold(HoldBy::Person, None)]);
    details.task.needs_you.as_mut().unwrap().causes = task.causes();
    details.task.merge.merger = task.merger();
    let [reason] = &Review::of(&task, &details).reasons[..] else {
        panic!("{:?}", task.causes());
    };
    assert_eq!(reason.title, "nook leaves the merge to you");
    let says = || Review::of(&task, &details).reasons.remove(0).says.unwrap();
    assert_eq!(says(), "You merge it, because you hold it back");
    let in_german = with_language(Language::German, says);
    assert_eq!(in_german, "Du mergst ihn, denn du hältst ihn zurück");
}

/// The places are from the daemon.
#[test]
fn the_files_that_a_reason_names_are_shown_together_and_before_the_pull_request() {
    let (_, mut details) = needs_review();
    let task = sample_task_to_merge([sample_hold_of_gate()]);
    let file = |path: &str| Place::File {
        path: path.to_owned(),
        line: None,
    };
    let url = "https://github.com/yournook/app/pull/40";
    let page = || Place::Page {
        url: url.to_owned(),
    };
    let mut shown = |places| {
        let mut causes = task.causes();
        causes[0].look_at = places;
        details.task.needs_you.as_mut().unwrap().causes = causes;
        Review::of(&task, &details).reasons.remove(0).evidence
    };
    let on_github = || Evidence::Page {
        url: url.to_owned(),
    };
    let paths = vec!["a.rs".to_owned(), "b.rs".to_owned()];
    assert_eq!(
        shown(vec![file("a.rs"), file("b.rs"), page()]),
        [Evidence::Files { paths }, on_github()]
    );
    let one = Evidence::File {
        path: "a.rs".to_owned(),
        line: None,
    };
    assert_eq!(shown(vec![file("a.rs"), page()]), [one, on_github()]);
}

#[test]
fn a_line_of_a_diff_has_a_place_for_a_note() {
    let patch = Patch::parse(b"diff --git a/a b/a\n@@ -4 +4 @@\n-old\n+new\n");
    let lines = &patch.files[0].hunks[0].lines;
    assert_eq!(lines[0].place(), Some((Side::Old, 4)));
    assert_eq!(lines[1].place(), Some((Side::New, 4)));
}

#[test]
fn what_was_asked_for_before_the_task_went_on_is_neither_shown_nor_seen() {
    let (task, details) = needs_review();
    let first = Reading::after(None, task.clone(), details.clone());
    assert!(first.still_is(first.edition(), &task));

    // It runs again while an answer is on its way.
    let mut again = task.clone();
    (again.state, again.runs) = (TaskState::Running, 3);
    assert!(!first.still_is(first.edition(), &again));

    // It needs a review again, with reasons at the same places.
    again.state = TaskState::NeedsReview;
    let mut new = details;
    new.runs = 3;
    let second = Reading::after(Some(&first), again.clone(), new);
    assert!(!second.still_is(first.edition(), &again));
    assert!(second.still_is(second.edition(), &again));
    assert_ne!(second.attempt(), first.attempt());
}

#[test]
fn the_same_reason_stays_open_only_within_an_attempt() {
    let (task, details) = needs_review();
    let first = Reading::after(None, task.clone(), details.clone());
    assert_eq!(first.open_reason(None, None, &task), Some(0));

    // One reason fewer, so the others have other places.
    let mut fewer = details.clone();
    fewer.signals.remove(0);
    let second = Reading::after(Some(&first), task.clone(), fewer);
    assert_eq!(second.open_reason(Some(&first), Some(2), &task), Some(1));
    assert_eq!(second.open_reason(Some(&first), Some(0), &task), None);
    // The person closed it.
    assert_eq!(second.open_reason(Some(&first), None, &task), None);

    // It had none while it ran.
    let mut none = details.clone();
    none.task.needs_you = None;
    let runs = Reading::after(None, task.clone(), none);
    assert_eq!(runs.open_reason(None, None, &task), None);
    assert_eq!(first.open_reason(Some(&runs), None, &task), Some(0));

    let mut another = details;
    another.commit = Some("another".to_owned());
    let third = Reading::after(Some(&first), task.clone(), another);
    assert_eq!(third.open_reason(Some(&first), Some(2), &task), Some(0));
}
