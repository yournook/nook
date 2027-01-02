use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};

use super::*;
use crate::fake::{Fake, until, window};
use crate::shell::Shell;
use crate::updates::tests::{Here, UPDATED, offered, stage};

fn is_shown(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> bool {
    cx.run_until_parked();
    let is_shown = shell.read_with(cx, |shell, _| shell.front::<NewVersion>().is_some());
    let is_open = cx.update(|_, cx| Updates::of(cx).read(cx).is_open());
    assert_eq!(is_open, is_shown);
    is_shown
}

/// Until the buttons are read.
fn read(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(3));
}

#[gpui::test]
fn enter_updates_once_the_offer_was_read(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let here = Here::start(cx);
    offered(&here, cx);
    here.steps(&["wait", UPDATED]);
    cx.simulate_keystrokes("enter");
    assert!(matches!(stage(cx), Stage::Offer(_)));
    read(cx);

    cx.simulate_keystrokes("enter");
    until(cx, |cx| matches!(stage(cx), Stage::Updating(_)));
    // What goes on has no button for it.
    read(cx);
    cx.simulate_keystrokes("enter");
    assert!(is_shown(&shell, cx));
    until(cx, |_| here.count("self update") == 1);
    cx.simulate_keystrokes("escape");
    assert!(!is_shown(&shell, cx));
    assert!(matches!(stage(cx), Stage::Updating(_)));
}

#[gpui::test]
fn later_closes_the_dialog_and_takes_the_line_away(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let here = Here::start(cx);
    offered(&here, cx);
    let has_line =
        |cx: &mut VisualTestContext| cx.update(|_, cx| Updates::of(cx).read(cx).line().is_some());
    until(cx, has_line);
    assert!(is_shown(&shell, cx));

    cx.update(|window, cx| choose(Choice::Later, window, cx));

    assert!(!is_shown(&shell, cx));
    until(cx, |cx| !has_line(cx));
}

#[gpui::test]
fn the_dialog_is_opened_once(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    Here::start(cx);
    cx.update(open);
    cx.update(open);
    assert!(is_shown(&shell, cx));
    cx.update(|window, cx| choose(Choice::Close, window, cx));
    assert!(!is_shown(&shell, cx));
    assert!(shell.read_with(cx, |shell, _| shell.is_board_in_front()));
}
