use gpui::{TestAppContext, VisualTestContext};
use nook_app_model::nook_protocol::task::TaskState;

use super::*;
use crate::devices;
use crate::fake::{Fake, key, until, window as window_of};
use crate::settings::tests::with_file;

/// How often nook was heard.
#[derive(Default)]
pub(super) struct Sounds(pub usize);

impl Global for Sounds {}

/// One more task needs the person, and the time to gather others is over.
fn tell(cx: &mut VisualTestContext) -> (usize, usize) {
    hear(&[NookEvent::Waiting(vec![key(1)])], cx)
}

/// How many sounds and notifications there are then.
fn hear(events: &[NookEvent], cx: &mut VisualTestContext) -> (usize, usize) {
    let home = tempfile::tempdir().unwrap();
    cx.update(|_, cx| {
        devices::start(home.path(), cx);
        cx.set_global(Sounds::default());
        follow(cx);
        for event in events {
            Nook::of(cx).update(cx, |_, cx| cx.emit(event.clone()));
        }
    });
    cx.run_until_parked();
    cx.executor().advance_clock(GATHER);
    cx.run_until_parked();
    let sounds = cx.update(|_, cx| cx.global::<Sounds>().0);
    (sounds, cx.cx.shown_system_notifications().len())
}

fn away(cx: &mut VisualTestContext) {
    cx.update(|_, cx| cx.set_app_identity("dev.yournook.nook.test", "nook"));
    cx.simulate_visibility_change(gpui::WindowVisibility::Hidden);
}

#[gpui::test]
fn a_task_is_heard_also_while_the_person_looks_at_the_app(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window_of(&Fake::new(), cx);
    cx.update(|_, cx| cx.set_app_identity("dev.yournook.nook.test", "nook"));
    assert_eq!(tell(cx), (1, 0));
}

#[gpui::test]
fn a_notification_and_a_sound_come_while_the_person_is_away(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window_of(&Fake::new(), cx);
    away(cx);
    assert_eq!(tell(cx), (1, 1));
}

#[gpui::test]
fn what_nook_merged_is_shown_and_not_heard(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window_of(&Fake::new(), cx);
    away(cx);
    let merged = NookEvent::Merged(vec![key(1)]);
    assert_eq!(hear(std::slice::from_ref(&merged), cx), (0, 1));
    let shown = cx.cx.shown_system_notifications();
    assert_eq!(shown[0].title, "nook merged task 1");
    assert_eq!(shown[0].body, "App · one");
    // What needs the person comes in the same moment.
    let both = [merged, NookEvent::Waiting(vec![key(1)])];
    assert_eq!(hear(&both, cx), (1, 3));
}

#[gpui::test]
fn several_merged_tasks_are_one_notification(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window_of(&Fake::new(), cx);
    away(cx);
    let merged = [1, 2].map(|task| NookEvent::Merged(vec![key(task)]));
    assert_eq!(hear(&merged, cx), (0, 1));
    let shown = cx.cx.shown_system_notifications();
    assert_eq!(shown[0].title, "nook merged 2 tasks");
}

#[gpui::test]
fn without_sound_there_is_only_the_notification(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window_of(&Fake::new(), cx);
    away(cx);
    let _home = with_file("[notify]\nsound = false\n", cx);
    assert_eq!(tell(cx), (0, 1));
}

#[gpui::test]
fn without_notifications_there_is_only_the_sound(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window_of(&Fake::new(), cx);
    away(cx);
    let _home = with_file("[notify]\ndesktop = false\n", cx);
    assert_eq!(tell(cx), (1, 0));
}

#[gpui::test]
fn what_needs_nobody_anymore_is_not_heard(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (_shell, _files, cx) = window_of(&fake, cx);
    fake.change(|state| {
        state
            .decided
            .insert((key(1).project, key(1).task), TaskState::Merged);
    });
    until(cx, |cx| {
        cx.update(|_, cx| {
            !Nook::read(cx)
                .snapshot()
                .task(&key(1))
                .is_some_and(nook_app_model::nook_protocol::task::Task::needs_person)
        })
    });
    assert_eq!(tell(cx), (0, 0));
}
