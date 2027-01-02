use gpui::{TestAppContext, VisualTestContext};
use nook_app_model::notes::{LinePlace, Side};
use nook_app_model::review::{Attempt, Review};

use super::{Notes, Written};
use crate::fake::{Fake, key, until, window};
use crate::nook::Nook;
use crate::shell::tests::said;

fn about(cx: &mut VisualTestContext) -> Attempt {
    cx.update(|_, cx| {
        let task = Nook::read(cx).snapshot().task(&key(1)).unwrap();
        Attempt {
            run: task.runs,
            commit: task.commit.clone(),
        }
    })
}

fn write(line: u32, text: &str, cx: &mut VisualTestContext) {
    let note = Written {
        task: key(1),
        attempt: about(cx),
        place: LinePlace {
            path: "a.rs".to_owned(),
            line,
            side: Side::New,
        },
        text: text.to_owned(),
    };
    cx.update(|_, cx| Nook::of(cx).update(cx, |nook, cx| nook.write_note(note, cx)));
}

fn shown(cx: &mut VisualTestContext) -> Vec<(u32, String)> {
    let about = about(cx);
    let notes: Notes = cx.update(|_, cx| Nook::read(cx).notes(&key(1), &about));
    let notes = notes.into_iter().map(|(place, text)| (place.line, text));
    notes.collect()
}

fn is_only_here(cx: &mut VisualTestContext) -> bool {
    cx.update(|_, cx| Nook::read(cx).unsent().is_some())
}

#[gpui::test]
fn a_note_is_shown_at_once_and_is_over_to_the_daemon_soon(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (_shell, _files, cx) = window(&fake, cx);
    fake.state().holds = Some("note");
    write(7, " Why? \n", cx);
    write(3, "And this?", cx);
    let expected = [(3, "And this?".to_owned()), (7, "Why?".to_owned())];
    assert_eq!(shown(cx), expected);
    assert!(is_only_here(cx));
    fake.state().holds = None;
    until(cx, |cx| !is_only_here(cx));
    until(cx, |cx| shown(cx) == expected);

    // The same again is nothing to send.
    let asked = fake.count("note");
    write(7, "Why?", cx);
    assert!(!is_only_here(cx));
    assert_eq!(fake.count("note"), asked);
    write(7, "", cx);
    assert_eq!(shown(cx), expected[..1]);
    until(cx, |cx| !is_only_here(cx));
    until(cx, |cx| shown(cx) == expected[..1]);
}

#[gpui::test]
fn a_note_that_the_daemon_does_not_take_stays_and_the_person_hears_it(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    fake.state().fails = true;
    write(7, "Why?", cx);
    until(cx, |cx| !said(&shell, cx).is_empty());
    let told = said(&shell, cx);
    assert!(
        told.starts_with("The note is only in this window."),
        "{told}"
    );
    assert_eq!(shown(cx), [(7, "Why?".to_owned())]);
    assert!(is_only_here(cx));
}

#[gpui::test]
fn a_settled_note_is_not_on_its_line_anymore(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (_shell, _files, cx) = window(&fake, cx);
    write(7, "Why?", cx);
    until(cx, |cx| !is_only_here(cx) && !shown(cx).is_empty());
    let settle = |is_settled: bool, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            Nook::of(cx).update(cx, |nook, cx| {
                let number = nook.snapshot().task(&key(1)).unwrap().line_notes[0].number;
                nook.settle_note(&key(1), number, is_settled, cx);
            });
        });
    };
    settle(true, cx);
    until(cx, |cx| shown(cx).is_empty());
    settle(false, cx);
    until(cx, |cx| !shown(cx).is_empty());
}

#[gpui::test]
fn what_was_seen_is_known_to_every_window_until_the_task_runs_again(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (_shell, _files, cx) = window(&fake, cx);
    let review = cx.update(|_, cx| {
        let nook = Nook::read(cx);
        let details = nook.machine().details(&key(1)).unwrap();
        Review::of(nook.snapshot().task(&key(1)).unwrap(), &details)
    });
    let left = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| review.left(Nook::read(cx).snapshot().task(&key(1)).unwrap()))
    };
    let all = review.things.len();
    assert_eq!(left(cx), all);
    let run = about(cx).run;
    cx.update(|_, cx| {
        Nook::of(cx).update(cx, |nook, cx| {
            nook.note_seen(&key(1), run, &review.things[0], cx);
        });
    });
    until(cx, |cx| left(cx) == all - 1);
    fake.change(|state| state.run = 3);
    until(cx, |cx| left(cx) == all);
}
