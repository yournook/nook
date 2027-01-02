use gpui::{Entity, TestAppContext, VisualTestContext};
use nook_app_model::nook_protocol::task::TaskState;
use nook_app_model::notes::{Notes, Side};
use nook_app_model::review::Attempt;

use super::*;
use crate::fake::{Fake, key, until, window as window_of};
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

    // Until the person has agreed, and then it does end.
    assert!(!cx.update(|_, cx| may_end(cx)));
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(3));
    press("enter", cx);
    assert!(cx.update(|_, cx| may_end(cx)));
}

#[gpui::test]
fn only_what_can_still_be_sent_is_asked_about(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (_shell, _files, cx) = window_of(&fake, cx);
    let about = Attempt {
        run: 2,
        commit: None,
    };
    let write = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            Nook::of(cx).update(cx, |nook, cx| {
                nook.keep_draft(&key(1), &about, "Use tabs", cx);
                let note = |notes: &mut Notes| notes.write("a.rs", (Side::New, 1), "Why?");
                nook.change_notes(&key(1), &about, note, cx);
                nook.keep_draft(&key(99), &about, "It is gone", cx);
            });
        });
    };
    let unsent = |cx: &mut VisualTestContext| cx.update(|_, cx| Nook::read(cx).unsent().cloned());
    let phase = |phase: TaskState, cx: &mut VisualTestContext| {
        fake.change(|state| state.phase = phase);
        until(cx, |cx| {
            cx.update(|_, cx| {
                let snapshot = Nook::read(cx).snapshot();
                snapshot
                    .task(&key(1))
                    .is_some_and(|task| task.state == phase)
            })
        });
    };
    write(cx);
    for stays in [
        TaskState::Running,
        TaskState::Failed,
        TaskState::NeedsReview,
    ] {
        phase(stays, cx);
        assert_eq!(unsent(cx), Some(key(1)), "{stays}");
    }
    for over in [TaskState::Passed, TaskState::Dropped, TaskState::Cleaned] {
        phase(over, cx);
        assert_eq!(unsent(cx), None, "{over}");
        phase(TaskState::NeedsReview, cx);
        assert_eq!(unsent(cx), None, "{over}");
        write(cx);
    }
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
