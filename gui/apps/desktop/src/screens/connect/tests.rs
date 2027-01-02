use std::time::Duration;

use gpui::{TestAppContext, VisualTestContext, point, px};

use super::*;
use crate::fake::{Fake, until, window};
use crate::machines::tests::{Other, shows, turn_to};
use crate::screens::project;
use crate::shell::Shell;
use crate::shell::tests::said as said_below;

fn press(keys: &str, cx: &mut VisualTestContext) {
    // Long enough to read a question.
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn problem(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Option<String> {
    let view = shell.read_with(cx, |shell, _| shell.front::<Connect>())?;
    view.read_with(cx, |view, _| {
        view.sending.problem.as_ref().map(ToString::to_string)
    })
}

#[gpui::test]
fn a_link_that_is_pasted_connects_after_a_question(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let other = Other::new();
    cx.update(|window, cx| open(None, window, cx));
    cx.run_until_parked();
    cx.simulate_input("nonsense");
    press("enter", cx);
    assert!(problem(&shell, cx).unwrap().contains("not a code"));

    press("cmd-a", cx);
    cx.simulate_input(&other.link());
    press("enter", cx);
    assert_eq!(problem(&shell, cx), None);
    assert_eq!(other.host.devices().len(), 0, "it asks first");
    press("enter", cx);
    until(cx, |cx| shows(cx).1.as_deref() == Some("three"));
    assert_eq!(other.host.devices().len(), 1);
    assert_eq!(said_below(&shell, cx), "Connected to Studio.");
    assert!(shell.read_with(cx, |shell, _| shell.is_board_in_front()));
}

#[gpui::test]
fn a_link_from_outside_connects_nothing_by_itself(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let other = Other::new();
    let link = other.link();
    cx.update(|window, cx| open(Some(&link), window, cx));
    cx.run_until_parked();
    assert!(
        shell
            .read_with(cx, |shell, _| shell.front::<Connect>())
            .is_some()
    );
    press("escape", cx);
    assert!(other.host.has_valid_code());

    // Somebody else used it.
    other.pair(cx);
    cx.update(|window, cx| open(Some(&link), window, cx));
    press("enter", cx);
    until(cx, |cx| {
        problem(&shell, cx).is_some_and(|it| it.contains("did not accept the code"))
    });
    press("escape", cx);

    cx.update(|window, cx| open(Some("nook://pair?c=x"), window, cx));
    cx.run_until_parked();
    assert!(shell.read_with(cx, |shell, _| shell.is_board_in_front()));
    assert!(said_below(&shell, cx).starts_with(not_connected()));
}

#[gpui::test]
fn a_machine_that_is_removed_is_not_shown_anymore(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let other = Other::new();
    let there = other.pair(cx);
    turn_to(&there, cx);
    until(cx, |cx| shows(cx).1.as_deref() == Some("three"));
    let machine = cx.update(|_, cx| machines::all(cx).pop().unwrap());
    cx.update(|window, cx| open_menu(&machine, point(px(9.), px(9.)), window, cx));
    press("down enter", cx);
    assert_eq!(
        cx.update(|_, cx| machines::all(cx).len()),
        2,
        "it asks first"
    );
    press("cmd-enter", cx);
    until(cx, |cx| {
        shows(cx) == (MachineId::this_computer(), Some("one".to_owned()))
    });
    assert_eq!(cx.update(|_, cx| machines::all(cx).len()), 1);
}

#[gpui::test]
fn a_project_of_another_machine_is_added_by_its_path(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let other = Other::new();
    let there = other.pair(cx);
    turn_to(&there, cx);
    until(cx, |cx| shows(cx).1.is_some());
    other.fake.state().fails = true;
    cx.update(project::add);
    cx.run_until_parked();
    cx.simulate_input("/work/shop");
    press("enter", cx);
    until(cx, |_| other.fake.count("propose /work/shop") == 1);
    // What was written stays until it is right.
    let is_open =
        |cx: &mut VisualTestContext| !shell.read_with(cx, |shell, _| shell.is_board_in_front());
    assert!(is_open(cx));
    other.fake.state().fails = false;
    until(cx, |cx| {
        // Once it is closed, the key would open a task.
        let is_closed = !is_open(cx);
        if !is_closed {
            press("enter", cx);
        }
        is_closed
    });
}
