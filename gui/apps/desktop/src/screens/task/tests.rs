use std::time::Duration;

use gpui::{Entity, Focusable as _, Modifiers, TestAppContext, VisualTestContext};
use nook_app_model::TaskKey;
use nook_app_model::action::Do;
use nook_app_model::nook_protocol::task::TaskState;
use nook_app_model::notes::Side;

use super::{TaskWindow, open};
use crate::fake::{Fake, key, key_in, until, window};
use crate::nook::Nook;
use crate::screens::decide::Asking;
use crate::screens::talk::Talk;
use crate::shell::tests::said;
use crate::shell::{Shell, close};

/// Longer than an enter takes to come again.
const READ: Duration = Duration::from_secs(3);

/// What is in front, once its details are there.
fn front(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Entity<TaskWindow> {
    let front =
        |cx: &mut VisualTestContext| shell.read_with(cx, |shell, _| shell.front::<TaskWindow>());
    until(cx, |cx| {
        front(cx).is_some_and(|it| it.read_with(cx, |it, _| it.read.is_some()))
    });
    cx.executor().advance_clock(READ);
    front(cx).unwrap()
}

fn open_task(
    key: &TaskKey,
    shell: &Entity<Shell>,
    cx: &mut VisualTestContext,
) -> Entity<TaskWindow> {
    cx.update(|window, cx| open(key.clone(), window, cx));
    front(shell, cx)
}

fn press(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn shown(view: &Entity<TaskWindow>, cx: &mut VisualTestContext) -> TaskKey {
    view.read_with(cx, |view, _| view.key.clone())
}

fn text(view: &Entity<TaskWindow>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |view, cx| view.field.read(cx).text().to_owned())
}

fn write(view: &Entity<TaskWindow>, text: &str, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        let field = view.read(cx).field.clone();
        field.update(cx, |field, cx| field.set_text(text, cx));
    });
    cx.run_until_parked();
}

fn reject(view: &Entity<TaskWindow>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| view.update(cx, |view, cx| view.reject(window, cx)));
}

fn is_board(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> bool {
    cx.run_until_parked();
    shell.read_with(cx, |shell, _| shell.is_board_in_front())
}

fn opens_next(is_on: bool, cx: &mut VisualTestContext) {
    cx.update(|_, cx| Nook::of(cx).update(cx, |nook, cx| nook.open_next_task(is_on, cx)));
}

/// Waits for the question of an approval and answers it, without waiting for the daemon.
fn approve(asked: &str, fake: &Fake, cx: &mut VisualTestContext) {
    press(cx, "a");
    until(cx, |cx| {
        cx.executor().advance_clock(READ);
        cx.simulate_keystrokes("cmd-enter");
        fake.count(asked) > 0
    });
}

#[gpui::test]
fn a_key_decides_about_the_task_in_front_wherever_the_keys_go(cx: &mut TestAppContext) {
    for (pressed, by, state) in [
        ("a", Do::Approve, TaskState::NeedsReview),
        ("r", Do::Reject, TaskState::NeedsReview),
        ("m", Do::Merge, TaskState::Passed),
        ("shift-d", Do::Drop, TaskState::NeedsReview),
        ("s", Do::Stop, TaskState::Running),
    ] {
        let fake = Fake::new();
        fake.state().phase = state;
        let mut app = cx.new_app();
        let (shell, _files, cx) = window(&fake, &mut app);
        open_task(&key(1), &shell, cx);
        let chosen = shell.read_with(cx, |shell, _| shell.chosen().cloned());
        assert_eq!(chosen, Some(key(2)));
        cx.update(|window, cx| {
            let board = shell.focus_handle(cx);
            window.focus(&board, cx);
        });
        press(cx, pressed);
        let asks = shell.read_with(cx, |shell, _| shell.front::<Asking>());
        let asks = asks.unwrap_or_else(|| panic!("{pressed} asks nothing"));
        let about = asks.read_with(cx, |asks, _| (asks.key.clone(), asks.by));
        assert_eq!(about, (key(1), by));
    }
}

#[gpui::test]
fn after_another_project_a_key_still_decides_about_what_is_shown(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let view = open_task(&key(1), &shell, cx);
    press(cx, "tab");
    assert_eq!(shown(&view, cx), key_in("web", 2));
    front(&shell, cx);
    let has_keys = cx.update(|window, cx| view.focus_handle(cx).is_focused(window));
    assert!(has_keys);
    press(cx, "tab");
    assert_eq!(shown(&view, cx), key_in("web", 1));
    front(&shell, cx);
    approve("decide web 1", &fake, cx);
    let asked = fake.state().asked.clone();
    assert!(
        !asked
            .iter()
            .any(|it| it.starts_with("decide") && it != "decide web 1")
    );
}

#[gpui::test]
fn a_rejection_ends_without_its_window(cx: &mut TestAppContext) {
    for (fails, says) in [
        (false, "Rejected task 1"),
        (true, "Task 1 is not rejected."),
    ] {
        let mut app = cx.new_app();
        let fake = Fake::new();
        let (shell, _files, cx) = window(&fake, &mut app);
        cx.update(|_, cx| cx.set_app_identity("dev.yournook.nook.test", "nook"));
        let view = open_task(&key(1), &shell, cx);
        write(&view, "wrong", cx);
        fake.state().holds = Some("decide");
        reject(&view, cx);
        until(cx, |_| fake.count("decide 1") > 0);
        drop((view, shell));
        cx.update(|window, _| window.remove_window());
        fake.state().fails = fails;
        fake.state().holds = None;
        until(cx, |cx| {
            !cx.cx.update(|cx| Nook::read(cx).is_rejected(&key(1)))
        });
        let kept = cx.cx.update(|cx| Nook::read(cx).draft(&key(1)).to_owned());
        assert_eq!(kept, if fails { "wrong" } else { "" });
        let told = cx.cx.shown_system_notifications();
        assert_eq!(told.len(), 1);
        assert!(told[0].title.starts_with(says), "{told:?}");
        assert_eq!(told[0].body.contains("disk is full"), fails);
    }
}

#[gpui::test]
fn what_was_sent_leaves_every_window_of_the_task(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let first = open_task(&key(1), &shell, cx);
    let second = open_task(&key(1), &shell, cx);
    write(&second, "wrong", cx);
    assert_eq!(text(&first, cx), "wrong");
    fake.state().holds = Some("decide");
    reject(&second, cx);
    until(cx, |_| fake.count("decide 1") > 0);
    // Opened again while it is sent.
    cx.update(close);
    cx.run_until_parked();
    let third = open_task(&key(1), &shell, cx);
    assert_eq!(text(&third, cx), "wrong");
    fake.state().holds = None;
    until(cx, |cx| said(&shell, cx).starts_with("Rejected"));
    cx.run_until_parked();
    assert_eq!(
        (text(&first, cx).as_str(), text(&third, cx).as_str()),
        ("", "")
    );
}

#[gpui::test]
fn a_note_is_drawn_in_every_window_of_the_task(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let first = open_task(&key(1), &shell, cx);
    let viewer = first.read_with(cx, |view, _| view.viewer.clone());
    cx.update(|window, cx| {
        viewer.update(cx, |viewer, cx| {
            viewer.show(super::Shown::Changes, window, cx);
        });
    });
    let has_notes = |cx: &mut VisualTestContext| viewer.read_with(cx, |it, _| !it.notes.is_empty());
    until(cx, |_| fake.count("text") > 0);
    cx.run_until_parked();
    let attempt = first.read_with(cx, |view, _| view.attempt().unwrap());
    let change = |text: &'static str, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let write = |notes: &mut super::Notes| notes.write("src/lib.rs", (Side::New, 1), text);
            Nook::of(cx).update(cx, |nook, cx| {
                nook.change_notes(&key(1), &attempt, write, cx);
            });
        });
    };
    change("Why?", cx);
    until(cx, has_notes);
    change("", cx);
    until(cx, |cx| !has_notes(cx));
}

#[gpui::test]
fn a_text_about_an_earlier_run_says_so_until_it_is_written_anew(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let view = open_task(&key(1), &shell, cx);
    let is_old = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, cx| {
            Nook::read(cx).is_draft_old(&view.key, &view.attempt().unwrap())
        })
    };
    write(&view, "line 12", cx);
    assert!(!is_old(cx));
    fake.change(|state| state.run = 3);
    until(cx, is_old);
    assert_eq!(text(&view, cx), "line 12");
    write(&view, "line 12 and 13", cx);
    assert!(is_old(cx));
    write(&view, "", cx);
    write(&view, "line 20", cx);
    assert!(!is_old(cx));
}

#[gpui::test]
fn no_text_is_sent_where_the_person_cannot_read_it(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let view = open_task(&key(1), &shell, cx);
    write(&view, "wrong", cx);
    press(cx, "w");
    assert!(!view.read_with(cx, TaskWindow::is_review));
    press(cx, "r");
    assert!(view.read_with(cx, |view, cx| view.is_review(cx) && !view.is_rejected(cx)));
    press(cx, "enter");
    until(cx, |_| fake.count("decide 1") > 0);
}

#[gpui::test]
fn a_decision_closes_the_window_that_asked(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    open_task(&key(1), &shell, cx);
    approve("decide 1", &fake, cx);
    until(cx, |cx| said(&shell, cx).starts_with("Approved task 1"));
    assert!(is_board(&shell, cx));

    // So does what was written beside the evidence.
    let view = open_task(&key(2), &shell, cx);
    write(&view, "wrong", cx);
    reject(&view, cx);
    until(cx, |cx| said(&shell, cx).starts_with("Rejected task 2"));
    assert!(is_board(&shell, cx));
}

#[gpui::test]
fn a_decision_goes_on_to_the_task_after_it_until_none_is_left(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    opens_next(true, cx);
    let view = open_task(&key(2), &shell, cx);
    for (now, next) in [
        ("decide 2", Some(key(1))),
        ("decide 1", Some(key_in("web", 2))),
        ("decide web 2", Some(key_in("web", 1))),
        ("decide web 1", None),
    ] {
        approve(now, &fake, cx);
        let Some(next) = next else {
            break;
        };
        until(cx, |cx| shown(&view, cx) == next);
        assert_eq!(front(&shell, cx), view);
    }
    until(cx, |cx| is_board(&shell, cx));
}

#[gpui::test]
fn a_failure_leaves_everything_open(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    opens_next(true, cx);
    let view = open_task(&key(1), &shell, cx);
    press(cx, "a");
    until(cx, |cx| {
        cx.executor().advance_clock(READ);
        fake.state().holds = Some("decide");
        cx.simulate_keystrokes("cmd-enter");
        fake.count("decide 1") > 0
    });
    fake.state().fails = true;
    fake.state().holds = None;
    until(cx, |cx| {
        let asks = shell.read_with(cx, |shell, _| shell.front::<Asking>());
        asks.is_some_and(|asks| asks.read_with(cx, |asks, _| asks.sending.problem.is_some()))
    });
    press(cx, "escape");
    write(&view, "wrong", cx);
    reject(&view, cx);
    until(cx, |cx| {
        said(&shell, cx).starts_with("Task 1 is not rejected.")
    });
    assert_eq!(front(&shell, cx), view);
    assert_eq!(shown(&view, cx), key(1));
}

#[gpui::test]
fn a_late_decision_touches_nothing_else(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    fake.state().holds = Some("decide");
    let view = open_task(&key(2), &shell, cx);
    write(&view, "wrong", cx);
    reject(&view, cx);
    until(cx, |_| fake.count("decide 2") > 0);
    // The same window shows another task by now.
    press(cx, "tab");
    assert_eq!(shown(&view, cx), key(1));
    fake.state().holds = None;
    until(cx, |cx| said(&shell, cx).starts_with("Rejected task 2"));
    assert_eq!(front(&shell, cx), view);
    assert_eq!(shown(&view, cx), key(1));

    // A dialog in which the person writes is over it.
    fake.state().holds = Some("decide");
    write(&view, "wrong too", cx);
    reject(&view, cx);
    until(cx, |_| fake.count("decide 1") > 0);
    press(cx, "cmd-n");
    cx.simulate_input("a long text");
    fake.state().holds = None;
    until(cx, |cx| said(&shell, cx).starts_with("Rejected task 1"));
    assert!(!is_board(&shell, cx));
    assert!(shell.read_with(cx, |shell, _| shell.front::<TaskWindow>().is_none()));
    press(cx, "escape");
    assert_eq!(front(&shell, cx), view);

    // So is another window of the same task.
    fake.state().holds = Some("decide");
    let web = key_in("web", 1);
    let asked = open_task(&web, &shell, cx);
    write(&asked, "wrong", cx);
    reject(&asked, cx);
    until(cx, |_| fake.count("decide web 1") > 0);
    let other = open_task(&web, &shell, cx);
    fake.state().holds = None;
    until(cx, |cx| {
        !cx.update(|_, cx| Nook::read(cx).is_rejected(&web))
    });
    assert_eq!(front(&shell, cx), other);
}

#[gpui::test]
fn an_enter_that_is_doubled_or_held_decides_nothing_about_the_next_task(cx: &mut TestAppContext) {
    for how in ["doubled", "held"] {
        let mut app = cx.new_app();
        let fake = Fake::new();
        let (shell, _files, cx) = window(&fake, &mut app);
        opens_next(true, cx);
        let view = open_task(&key(2), &shell, cx);
        approve("decide 2", &fake, cx);
        let is_read = |cx: &mut VisualTestContext| {
            view.read_with(cx, |view, _| view.key == key(1) && view.read.is_some())
        };
        until(cx, is_read);
        let shown = |cx: &mut VisualTestContext| {
            let asks = shell.read_with(cx, |shell, _| shell.front::<Asking>().is_some());
            (view.read_with(cx, |view, _| view.reason), asks)
        };
        let before = shown(cx);
        if how == "held" {
            for _ in 0..50 {
                cx.executor().advance_clock(Duration::from_millis(90));
                press(cx, "cmd-enter");
            }
        } else {
            cx.simulate_modifiers_change(Modifiers::none());
            press(cx, "cmd-enter");
        }
        assert_eq!(shown(cx), before, "{how}");
        // Pressed anew, once it was there to read.
        cx.simulate_modifiers_change(Modifiers::none());
        cx.executor().advance_clock(READ);
        press(cx, "cmd-enter");
        assert_ne!(shown(cx), before, "{how}");
    }
}

#[gpui::test]
fn only_a_window_of_the_task_has_the_switch(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let has_switch = |cx: &mut VisualTestContext| {
        let asks = shell.read_with(cx, |shell, _| shell.front::<Asking>().unwrap());
        asks.read_with(cx, |asks, _| asks.from.is_some())
    };
    press(cx, "a");
    assert!(!has_switch(cx));
    press(cx, "escape");
    open_task(&key(1), &shell, cx);
    press(cx, "a");
    assert!(has_switch(cx));
}

#[gpui::test]
fn what_is_written_while_a_rejection_is_sent_stays(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let view = open_task(&key(1), &shell, cx);
    let attempt = view.read_with(cx, |view, _| view.attempt().unwrap());
    let note = |line: u32, text: &'static str, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let write = |notes: &mut super::Notes| notes.write("a.rs", (Side::New, line), text);
            Nook::of(cx).update(cx, |nook, cx| {
                nook.change_notes(&key(1), &attempt, write, cx);
            });
        });
    };
    note(1, "Why?", cx);
    write(&view, "wrong", cx);
    fake.state().holds = Some("decide");
    reject(&view, cx);
    until(cx, |_| fake.count("decide 1") > 0);
    note(1, "Why 3?", cx);
    note(2, "And this?", cx);
    write(&view, "wrong, and more", cx);
    fake.state().holds = None;
    until(cx, |cx| said(&shell, cx).starts_with("Rejected task 1"));
    cx.update(|_, cx| {
        let nook = Nook::read(cx);
        let notes = nook.notes(&key(1), &attempt).unwrap();
        assert_eq!(notes.reason(), "a.rs:1  Why 3?\na.rs:2  And this?");
        assert_eq!(nook.draft(&key(1)), "wrong, and more");
    });
}

#[gpui::test]
fn a_rejection_from_the_board_goes_to_where_what_was_written_is(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let view = open_task(&key(2), &shell, cx);
    write(&view, "wrong", cx);
    cx.update(close);
    press(cx, "r");
    let view = front(&shell, cx);
    assert_eq!(
        (shown(&view, cx), text(&view, cx).as_str()),
        (key(2), "wrong")
    );
    write(&view, "", cx);
    press(cx, "escape r");
    assert!(shell.read_with(cx, |shell, _| shell.front::<Asking>().is_some()));
}

#[gpui::test]
fn an_agent_that_waits_is_answered_in_its_conversation(cx: &mut TestAppContext) {
    let fake = Fake::new();
    (fake.state().phase, fake.state().waits) = (TaskState::Running, true);
    let (shell, _files, cx) = window(&fake, cx);
    let view = open_task(&key(1), &shell, cx);
    view.read_with(cx, |view, _| {
        let review = &view.read.as_ref().unwrap().review;
        assert_eq!(review.reasons[0].title, "The agent waits for your answer");
        let first = &review.steps[0];
        assert_eq!(
            (first.by, first.name.as_str()),
            (Some(Do::Talk), "Go on talking")
        );
        assert!(first.goes_on);
    });
    press(cx, "i");
    assert!(shell.read_with(cx, |shell, _| shell.front::<Talk>().is_some()));
}

#[gpui::test]
fn a_question_that_is_open_while_the_task_goes_on_is_asked_anew(cx: &mut TestAppContext) {
    for (pressed, by, before, after) in [
        ("shift-d", Do::Drop, TaskState::Failed, TaskState::Passed),
        ("shift-t", Do::Retry, TaskState::Failed, TaskState::Failed),
        (
            "r",
            Do::Reject,
            TaskState::NeedsReview,
            TaskState::NeedsReview,
        ),
        ("s", Do::Stop, TaskState::Running, TaskState::Failed),
    ] {
        let fake = Fake::new();
        fake.state().phase = before;
        let mut app = cx.new_app();
        let (shell, _files, cx) = window(&fake, &mut app);
        open_task(&key(1), &shell, cx);
        press(cx, pressed);
        let asks = shell.read_with(cx, |shell, _| shell.front::<Asking>().unwrap());
        let is_asked = |cx: &mut VisualTestContext| asks.read_with(cx, |it, _| it.asked.is_some());
        until(cx, is_asked);
        cx.update(|_, cx| {
            let field = asks.read(cx).field();
            if let Some(field) = field {
                field.update(cx, |field, cx| field.set_text("why", cx));
            }
        });
        cx.run_until_parked();
        fake.change(|state| (state.run, state.phase) = (3, after));
        until(cx, |cx| {
            let run = |cx: &mut gpui::App| Nook::read(cx).snapshot().task(&key(1)).unwrap().runs;
            cx.update(|_, cx| run(cx) == 3)
        });
        let before = fake.state().asked.len();
        cx.update(|window, cx| asks.update(cx, |it, cx| it.perform(window, cx)));
        let problem = |cx: &mut VisualTestContext| {
            asks.read_with(cx, |it, _| it.sending.problem.clone().unwrap_or_default())
        };
        until(cx, |cx| !problem(cx).is_empty());
        if by == Do::Stop {
            assert_eq!(problem(cx), "Task 1 is failed, so it cannot be stopped.");
            assert!(!is_asked(cx));
        } else {
            until(cx, is_asked);
            cx.run_until_parked();
            let says = "The task has gone on since you opened this.";
            assert_eq!(problem(cx), says, "{by:?}");
            let text = |it: &Asking, cx: &gpui::App| {
                it.field().map(|field| field.read(cx).text().to_owned())
            };
            assert_eq!(asks.read_with(cx, text).as_deref(), Some("why"), "{by:?}");
        }
        // Nothing but the details was asked for.
        let asked = fake.state().asked[before..].to_vec();
        let sends = |it: &String| !(it.starts_with("details") || it == "text" || it == "log");
        assert!(!asked.iter().any(sends), "{asked:?}");
        assert_eq!(
            shell.read_with(cx, |shell, _| shell.front::<Asking>()),
            Some(asks)
        );
    }
}
