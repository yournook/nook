use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point, px};

use super::*;
use crate::fake::{Fake, window};
use crate::screens::issues::Issues;
use crate::screens::talk::Talk;
use crate::shell::tests::said;

fn press(keys: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn follows(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Option<(String, Vec<String>)> {
    cx.update(|window, cx| {
        let (first, follows) = shell.read(cx).what_follows(window, cx)?;
        Some((first, follows.into_iter().map(|it| it.key).collect()))
    })
}

fn talks(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> bool {
    shell.read_with(cx, |shell, _| shell.front::<Talk>().is_some())
}

#[gpui::test]
fn what_can_follow_the_first_key_is_listed_while_it_waits(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    assert_eq!(follows(&shell, cx), None);
    press("i", cx);
    let keys = ["t", "p", "g"].map(str::to_owned).to_vec();
    assert_eq!(follows(&shell, cx), Some(("i".to_owned(), keys)));
    press("p", cx);
    assert!(talks(&shell, cx));
    assert_eq!(follows(&shell, cx), None);
}

#[gpui::test]
fn a_wrong_second_key_does_nothing(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    // Alone, it opens the issues.
    press("i S", cx);
    let is_open = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, _| shell.front::<Issues>().is_some())
    };
    assert!(!is_open(cx) && !talks(&shell, cx));
    assert_eq!(follows(&shell, cx), None);
    press("S", cx);
    assert!(is_open(cx));
}

#[gpui::test]
fn the_second_key_is_for_what_was_chosen_at_the_first(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    press("i", cx);
    shell.update(cx, |shell, _| shell.chosen = None);
    press("t", cx);
    assert!(!talks(&shell, cx));
    assert_eq!(said(&shell, cx), "");
}

#[gpui::test]
fn a_click_forgets_the_first_key(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    press("i", cx);
    cx.simulate_click(point(px(5.), px(5.)), Modifiers::default());
    assert_eq!(follows(&shell, cx), None);
    press("p", cx);
    assert!(!talks(&shell, cx));
}
