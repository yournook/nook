use std::time::Duration;

use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowVisibility, point};
use nook_app_model::action::Do;

use super::*;
use crate::fake::{Fake, key, until, window};
use crate::nook::NookEvent;

const READ: Duration = Duration::from_secs(1);

/// Opens the dialog for an approval, and sends it. The answer is held.
fn approve(fake: &Fake, cx: &mut VisualTestContext) {
    cx.update(|window, cx| decide::start(&key(1), Do::Approve, None, window, cx));
    fake.state().holds = Some("decide");
    until(cx, |cx| {
        cx.executor().advance_clock(READ);
        cx.simulate_keystrokes("cmd-enter");
        fake.count("decide 1") > 0
    });
}

fn said(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
    shell.read_with(cx, |shell, _| {
        { shell.said.as_ref() }.map_or_else(String::new, |said| said.text.to_string())
    })
}

fn count(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> usize {
    cx.run_until_parked();
    shell.read_with(cx, |shell, _| shell.layers.len())
}

#[gpui::test]
fn a_late_answer_closes_the_dialog_that_asked_and_not_the_one_in_front(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    approve(&fake, cx);
    let asked = shell.read_with(cx, |shell, _| shell.layers[0].view.entity_id());
    cx.simulate_keystrokes("cmd-enter cmd-n");
    cx.simulate_input("a long text");
    assert_eq!(count(&shell, cx), 2);
    fake.state().holds = None;
    until(cx, |cx| said(&shell, cx).starts_with("Approved task 1"));
    assert_eq!(count(&shell, cx), 1);
    assert_ne!(
        shell.read_with(cx, |shell, _| shell.layers[0].view.entity_id()),
        asked
    );
    assert_eq!(fake.count("decide 1"), 1);

    // The keys are still in the field. Beside it, a click closes nothing that has a text.
    cx.simulate_input(" and more");
    cx.simulate_click(point(px(5.), px(5.)), Modifiers::default());
    assert_eq!(count(&shell, cx), 1);
    assert_eq!(said(&shell, cx), STAYS);
    cx.simulate_keystrokes("escape");
    assert_eq!(count(&shell, cx), 0);
}

#[gpui::test]
fn what_fails_is_said_also_if_its_dialog_is_closed(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    approve(&fake, cx);
    cx.simulate_keystrokes("escape");
    assert_eq!(count(&shell, cx), 0);
    fake.state().fails = true;
    fake.state().holds = None;
    until(cx, |cx| {
        let said = said(&shell, cx);
        said.starts_with("Not done: Approve task 1") && said.contains("disk is full")
    });
}

#[gpui::test]
fn a_click_beside_an_empty_dialog_closes_it(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    cx.simulate_keystrokes("cmd-n");
    assert_eq!(count(&shell, cx), 1);
    cx.simulate_click(point(px(5.), px(5.)), Modifiers::default());
    assert_eq!(count(&shell, cx), 0);
}

#[gpui::test]
fn escape_closes_the_search(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let is_open = |cx: &mut VisualTestContext| shell.read_with(cx, |shell, _| shell.find.is_some());
    cx.simulate_keystrokes("/");
    assert!(is_open(cx));
    cx.simulate_keystrokes("x escape");
    assert!(!is_open(cx));
}

#[gpui::test]
fn no_time_is_looked_at_while_the_window_is_hidden(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let ticks = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = ticks.clone();
    cx.update(|_, cx| {
        let count = move |_, event: &NookEvent, _: &mut App| {
            if matches!(event, NookEvent::Ticked) {
                counted.set(counted.get() + 1);
            }
        };
        cx.subscribe(&Nook::of(cx), count).detach();
    });
    let in_a_while = |cx: &mut VisualTestContext| {
        ticks.set(0);
        for _ in 0..3 {
            cx.executor().advance_clock(TICK);
            cx.run_until_parked();
        }
        ticks.get()
    };
    assert_eq!(in_a_while(cx), 3);
    cx.simulate_visibility_change(WindowVisibility::Hidden);
    assert_eq!(in_a_while(cx), 0);
    cx.simulate_visibility_change(WindowVisibility::Visible);
    assert_eq!(in_a_while(cx), 3);
}
