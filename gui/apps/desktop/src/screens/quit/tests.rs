use gpui::{Entity, TestAppContext, VisualTestContext};
use nook_app_model::review::Attempt;

use super::*;
use crate::fake::{Fake, key, window as window_of};
use crate::menu_bar;
use crate::screens::new_task::NewTaskDialog;

fn press(keys: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn quit_it(cx: &mut VisualTestContext) {
    cx.update(|_, cx| quit(cx));
    cx.run_until_parked();
}

fn is_asked(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> bool {
    shell.read_with(cx, |shell, _| shell.front::<Quit>().is_some())
}

#[gpui::test]
fn the_app_asks_once_before_it_ends_with_text_in_a_dialog(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window_of(&Fake::new(), cx);
    press("cmd-n", cx);
    quit_it(cx);
    assert!(!is_asked(&shell, cx));

    cx.simulate_input("Write this");
    quit_it(cx);
    quit_it(cx);
    assert!(is_asked(&shell, cx));
    // To keep it open.
    press("escape", cx);
    let dialog = shell.read_with(cx, |shell, _| shell.front::<NewTaskDialog>());
    assert!(dialog.is_some());
    press("escape", cx);
    quit_it(cx);
    assert!(!is_asked(&shell, cx));
}

#[gpui::test]
fn the_app_asks_about_what_was_written_for_an_agent(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window_of(&Fake::new(), cx);
    press("enter", cx);
    press("escape", cx);
    quit_it(cx);
    assert!(!is_asked(&shell, cx));

    let task = key(1);
    let about = Attempt {
        run: 1,
        commit: None,
    };
    cx.update(|_, cx| {
        Nook::of(cx).update(cx, |nook, cx| {
            nook.keep_draft(&task, &about, "Use tabs", cx);
        });
    });
    quit_it(cx);
    assert!(is_asked(&shell, cx));
}

#[gpui::test]
fn without_the_menu_bar_closing_the_window_asks_too(cx: &mut TestAppContext) {
    let (shell, files, cx) = window_of(&Fake::new(), cx);
    cx.update(|_, cx| {
        menu_bar::start(files.path(), cx);
        menu_bar::keep(false, cx).unwrap();
    });
    press("cmd-n", cx);
    cx.simulate_input("Write this");
    assert!(!cx.simulate_close());
    cx.run_until_parked();
    assert!(is_asked(&shell, cx));
    press("escape cmd-w", cx);
    assert!(is_asked(&shell, cx));
}
