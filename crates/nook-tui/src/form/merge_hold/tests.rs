use std::collections::BTreeSet;

use nook_protocol::event::{HoldBy, MergeFailed, Origin};
use nook_protocol::protocol::Request;
use nook_protocol::pull_request::event::samples::{sample_merge_started, sample_pull_request};
use nook_protocol::pull_request::merger::samples::{
    sample_hold, sample_hold_of_gate, sample_in_merge_queue, sample_status_to_merge,
};
use nook_protocol::pull_request::{HeldFor, PullRequestState, PullRequestStatus, numbers_of};
use nook_protocol::status::TaskReport;
use nook_protocol::task::Task;

use super::said;
use crate::action::Action;
use crate::app::{App, Bottom};
use crate::fixtures::*;
use crate::form::tests::{nothing_sent, only_request, requests};
use crate::golden::golden_screens;
use crate::text::wrap_between_words;
use crate::theme::Scheme;

use ratatui::crossterm::event::KeyCode;

type Recorded = nook_protocol::event::Event;

fn on_board(scheme: Scheme, (width, height): (u16, u16), task: Task) -> App {
    let mut app = app(scheme, vec![task]);
    render(&mut app, width, height);
    app
}

fn opened(scheme: Scheme, size: (u16, u16), task: &Task) -> App {
    let mut app = on_board(scheme, size, task.clone());
    let files = ["README.md", "src/invoice.rs", "src/plan.rs"].map(|path| (path, Some((1, 1))));
    open(
        &mut app,
        changed(results(task), &["Fix it"], &files),
        &named,
    );
    app
}

fn by_person() -> Recorded {
    sample_hold(HoldBy::Person, None)
}

fn refused() -> Recorded {
    Recorded::MergeFailed(MergeFailed {
        commit: sample_pull_request().commit,
        detail: "the branch is \u{1b}[31mprotected".to_owned(),
        was_held: false,
    })
}

fn screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let with_keys = |task: Task, keys: &str| {
        let mut app = on_board(scheme, size, task);
        type_keys(&mut app, keys);
        app
    };
    let all = || to_merge(1, [by_person(), sample_hold_of_gate(), refused()]);
    vec![
        ("merge-by-nook", opened(scheme, size, &to_merge(1, []))),
        (
            "merge-held",
            opened(scheme, size, &to_merge(1, [sample_hold_of_gate()])),
        ),
        (
            "merge-held-in-queue",
            opened(
                scheme,
                size,
                &to_merge(1, [sample_in_merge_queue(), by_person()]),
            ),
        ),
        ("merge-hold", with_keys(to_merge(1, []), "M")),
        (
            "merge-hold-in-queue",
            with_keys(to_merge(1, [sample_in_merge_queue()]), "M"),
        ),
        (
            "merge-release",
            with_keys(to_merge(1, [sample_hold_of_gate()]), "M"),
        ),
        ("merge-release-several", with_keys(all(), "M")),
    ]
}

#[test]
fn a_task_says_who_merges_it_and_the_dialogs_what_a_hold_and_its_end_do() {
    golden_screens(screens);
}

#[test]
fn a_hold_is_sent_for_the_task_that_nook_would_merge() {
    let mut app = on_board(Scheme::Plain, (120, 34), to_merge(1, []));
    type_keys(&mut app, "M");
    press(&mut app, KeyCode::Enter);
    let (.., request) = only_request(&mut app);
    assert!(
        matches!(request, Request::HoldMerge { task, held: true, .. } if task == id(1)),
        "{request:?}"
    );
}

/// The dialog was opened with the first events, and the others came since.
fn stays_after_a_release(shown: &[Recorded], since: &[Recorded]) -> Vec<HeldFor> {
    let mut app = on_board(Scheme::Plain, (120, 34), to_merge(1, shown.to_vec()));
    type_keys(&mut app, "M");
    screen(&mut app, (120, 34));
    let now = [shown, since].concat();
    let task = to_merge(1, now.clone());
    put(&mut app, task.clone());
    press(&mut app, KeyCode::Enter);
    let (.., request) = only_request(&mut app);
    let Request::HoldMerge {
        run, held, shown, ..
    } = request
    else {
        panic!("{request:?}");
    };
    assert!(!held && run.is_some());
    // What the daemon records.
    let ends = task.change_merge_holds(held, &shown);
    let ends = ends.into_iter().map(Recorded::MergeHeld);
    let holds = to_merge(1, now.into_iter().chain(ends)).merge_holds();
    holds.into_iter().map(|hold| hold.what).collect()
}

#[test]
fn a_release_sends_only_what_the_dialog_showed() {
    let by_lead = || sample_hold(HoldBy::Nobody, Some(Origin::Lead));
    let all = [by_person(), refused(), by_lead(), sample_hold_of_gate()];
    assert_eq!(stays_after_a_release(&all, &[]), []);

    let of_refusal = HeldFor::Refused("the branch is \u{1b}[31mprotected".to_owned());
    assert_eq!(
        stays_after_a_release(&[sample_hold_of_gate()], &[by_person(), refused()]),
        [HeldFor::ByPerson, of_refusal]
    );
    assert_eq!(
        stays_after_a_release(&[by_person(), refused()], &[by_lead()]),
        [HeldFor::By(Origin::Lead)]
    );
    // It came again, so the person has read only the one before.
    assert_eq!(
        stays_after_a_release(&[by_lead()], &[by_lead()]),
        [HeldFor::By(Origin::Lead)]
    );
}

#[test]
fn a_release_waits_until_every_reason_was_on_the_screen() {
    let size = (80, 24);
    let faults = (1..=20).map(|number| Origin::Unseen {
        why: format!("fault {number}."),
    });
    let names = (10..20).map(|number| number.to_string().repeat(45));
    let files = Origin::Files {
        names: names.collect(),
        more: 3,
    };
    for origins in [faults.collect(), vec![files]] {
        let holds = { origins.into_iter() }.map(|it| sample_hold(HoldBy::Nobody, Some(it)));
        let task = to_merge(1, holds);
        let mut app = on_board(Scheme::Plain, size, task.clone());
        type_keys(&mut app, "M");
        // It was not drawn yet.
        press(&mut app, KeyCode::Enter);

        let mut rows = BTreeSet::new();
        let (mut screens, mut room) = (0, 0);
        let sent = loop {
            let shown = screen(&mut app, size);
            for row in shown.lines().filter_map(|row| row.split('│').nth(1)) {
                room = row.chars().count() - 2;
                rows.insert(row.trim().to_owned());
            }
            screens += 1;
            press(&mut app, KeyCode::Enter);
            if let Some(sent) = requests(&mut app).pop() {
                break sent;
            }
            assert!(shown.contains("Read on"), "{shown}");
            // The next ones were not drawn yet.
            press(&mut app, KeyCode::Enter);
            let error = app.form.as_ref().unwrap().error.as_deref();
            let says = "Read on: after the last reason, enter lets nook merge it.";
            assert_eq!(error, Some(says));
        };
        assert!(screens > 1);
        for reason in nook_client::merge_hold::reasons(&task.merge_holds()) {
            for row in wrap_between_words(&reason, room, usize::MAX) {
                assert!(rows.contains(row.trim()), "{row}: {rows:#?}");
            }
        }
        let (.., Request::HoldMerge { shown, .. }) = sent else {
            panic!("{sent:?}");
        };
        assert_eq!(shown, numbers_of(&task.merge_holds()));
    }
}

/// An agent of a lead ran while the dialog was open.
#[test]
fn a_release_that_was_refused_is_asked_anew_with_what_holds_the_task_now() {
    let by_lead = || sample_hold(HoldBy::Nobody, Some(Origin::Lead));
    let again = to_merge(1, [by_person(), by_lead()]);
    let mut app = on_board(Scheme::Plain, (120, 34), to_merge(1, [by_person()]));
    type_keys(&mut app, "M");
    assert!(!screen(&mut app, (120, 34)).contains("A lead"));
    press(&mut app, KeyCode::Enter);
    let (form, purpose, _) = only_request(&mut app);

    let project = app.spaces.shown().project.clone();
    put(&mut app, again.clone());
    app.answered(answers::ran_again((form, purpose), project, 2));
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("· A lead started it"), "{shown}");
    press(&mut app, KeyCode::Enter);
    let (.., request) = only_request(&mut app);
    let numbers = numbers_of(&again.merge_holds());
    assert!(
        matches!(&request, Request::HoldMerge { run: Some(2), shown, .. } if *shown == numbers),
        "{request:?}"
    );
}

#[test]
fn the_key_says_why_there_is_nothing_to_hold() {
    let off = with_status(1, github(), 60);
    let refused_for_good = to_merge(
        1,
        [Recorded::PullRequestObserved(Box::new({
            let mut status = sample_status_to_merge();
            status.checks.clear();
            status
        }))],
    );
    let closed = to_merge(
        1,
        [Recorded::PullRequestObserved(Box::new(PullRequestStatus {
            state: PullRequestState::Closed,
            ..sample_status_to_merge()
        }))],
    );
    for (task, expected) in [
        (
            off,
            "When task 1 last started, the settings did not let nook merge it. Its next run reads \
             them again.",
        ),
        (
            refused_for_good,
            "You merge it, because no check ran on GitHub.",
        ),
        (
            closed,
            "nook does not merge it, because its pull request is closed.",
        ),
    ] {
        let mut app = on_board(Scheme::Plain, (120, 34), task);
        type_keys(&mut app, "M");
        nothing_sent(&mut app);
        let Bottom::Wrong(why) = &app.bottom else {
            panic!("{:?}", app.bottom);
        };
        assert_eq!(why, expected);
    }
}

#[test]
fn the_answer_says_what_happens_now() {
    let keys = app(Scheme::Plain, Vec::new()).keys();
    let hold = |task: Task, keys| said(Action::HoldMerge, &TaskReport::from(task), keys);
    let release = |task: Task| said(Action::LetNookMerge, &TaskReport::from(task), Some(&keys));
    let waits = to_merge(1, [by_person()]);
    assert_eq!(
        hold(waits.clone(), Some(&keys)),
        "nook does not merge task 1 by itself. m merges it, M lets nook do it."
    );
    assert_eq!(hold(waits, None), "nook does not merge task 1 by itself.");
    let started = Recorded::MergeStarted(sample_merge_started());
    assert_eq!(
        hold(to_merge(1, [started, by_person()]), Some(&keys)),
        "Held task 1 back. You hold it back, but GitHub may still merge it."
    );
    assert_eq!(
        release(to_merge(1, [])),
        "Nothing holds task 1 back now. nook merges it by itself."
    );
    assert_eq!(
        release(to_merge(1, [by_person()])),
        "Something new holds task 1 back by now. You merge it, because you hold it back. m merges it, \
         M lets nook do it."
    );
}
