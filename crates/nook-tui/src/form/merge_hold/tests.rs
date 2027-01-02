use nook_protocol::event::{HoldBy, MergeFailed, Origin};
use nook_protocol::protocol::Request;
use nook_protocol::pull_request::event::samples::{sample_merge_started, sample_pull_request};
use nook_protocol::pull_request::merger::samples::{
    sample_hold, sample_hold_of_gate, sample_in_merge_queue, sample_status_to_merge,
};
use nook_protocol::status::TaskReport;
use nook_protocol::task::Task;

use super::said;
use crate::action::Action;
use crate::app::{App, Bottom};
use crate::fixtures::*;
use crate::form::tests::{nothing_sent, only_request};
use crate::golden::golden_screens;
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

#[test]
fn a_release_sends_only_what_the_dialog_showed() {
    let mut app = on_board(
        Scheme::Plain,
        (120, 34),
        to_merge(1, [sample_hold_of_gate()]),
    );
    type_keys(&mut app, "M");
    // It came while the dialog was open, so the person has not seen it.
    put(&mut app, to_merge(1, [sample_hold_of_gate(), by_person()]));
    press(&mut app, KeyCode::Enter);
    let (.., request) = only_request(&mut app);
    let Request::HoldMerge {
        run, held, shown, ..
    } = request
    else {
        panic!("{request:?}");
    };
    let by_gate = to_merge(1, [sample_hold_of_gate()]);
    assert_eq!(shown, [by_gate.others_in_it()[0].number]);
    assert!(!held && run.is_some());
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
    let (form, purpose, request) = only_request(&mut app);
    assert!(
        matches!(&request, Request::HoldMerge { shown, .. } if shown.is_empty()),
        "{request:?}"
    );

    let project = app.spaces.shown().project.clone();
    put(&mut app, again.clone());
    app.answered(answers::ran_again((form, purpose), project, 2));
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("· A lead started it"), "{shown}");
    press(&mut app, KeyCode::Enter);
    let (.., request) = only_request(&mut app);
    let number = again.others_in_it()[0].number;
    assert!(
        matches!(&request, Request::HoldMerge { run: Some(2), shown, .. } if *shown == [number]),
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
    for (task, expected) in [
        (
            off,
            "The settings do not ask nook to merge task 1 by itself.",
        ),
        (
            refused_for_good,
            "You merge it, because no check ran on GitHub.",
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
