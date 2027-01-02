use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext, px, size};
use nook_app_model::action::Do;
use nook_app_model::review::Attempt;

use super::super::TaskWindow;
use super::{Content, GROWS, Shown};
use crate::fake::{Fake, key, until, window};
use crate::nook::Nook;
use crate::shell::Shell;

fn open(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Entity<TaskWindow> {
    cx.update(|window, cx| super::super::open(key(1), window, cx));
    cx.run_until_parked();
    let view = shell.read_with(cx, |shell, _| shell.front().unwrap());
    until(cx, |cx| is_read(&view, cx));
    view
}

fn is_read(view: &Entity<TaskWindow>, cx: &mut VisualTestContext) -> bool {
    cx.update(|_, cx| view.read(cx).read.is_some())
}

fn change<T>(
    view: &Entity<TaskWindow>,
    cx: &mut VisualTestContext,
    change: impl FnOnce(&mut TaskWindow, &mut gpui::Window, &mut gpui::Context<TaskWindow>) -> T,
) -> T {
    cx.update(|window, cx| view.update(cx, |view, cx| change(view, window, cx)))
}

/// The line that is added in the changes on the screen.
fn added(view: &Entity<TaskWindow>, cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|_, cx| match &view.read(cx).viewer.read(cx).content {
        Content::Patch(patch) => Some(patch.files[0].hunks[0].lines[1].text.clone()),
        _ => None,
    })
}

/// The first reason whose evidence comes from the daemon.
fn with_changes(view: &Entity<TaskWindow>, cx: &mut VisualTestContext) -> usize {
    let is_read = |shown| matches!(shown, Some(Shown::File { .. } | Shown::Changes));
    cx.update(|_, cx| {
        let mut reasons = view.read(cx).things().iter();
        let at = reasons.position(|it| is_read(it.evidence.first().map(Shown::from)));
        at.unwrap()
    })
}

fn has_seen(view: &Entity<TaskWindow>, at: usize, cx: &mut VisualTestContext) -> bool {
    cx.update(|_, cx| {
        let snapshot = Nook::read(cx).snapshot();
        view.read(cx).things()[at].was_seen(snapshot.task(&key(1)).unwrap())
    })
}

fn run(view: &Entity<TaskWindow>, cx: &mut VisualTestContext) -> u32 {
    cx.update(|_, cx| view.read(cx).read.as_ref().unwrap().review.run)
}

#[gpui::test]
fn a_window_that_stays_open_shows_and_marks_only_what_is_of_the_new_run(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let view = open(&shell, cx);
    let at = with_changes(&view, cx);
    change(&view, cx, |view, window, cx| {
        view.show_thing(at, window, cx);
    });
    until(cx, |cx| added(&view, cx).as_deref() == Some("old"));
    until(cx, |cx| has_seen(&view, at, cx));

    // The daemon answers about the new run, and then not yet with its changes.
    fake.change(|state| (state.run, state.added, state.holds) = (3, "new", Some("text")));
    until(cx, |cx| run(&view, cx) == 3);
    assert!(!has_seen(&view, at, cx));
    assert_ne!(added(&view, cx).as_deref(), Some("old"));
    fake.state().holds = None;
    until(cx, |cx| added(&view, cx).as_deref() == Some("new"));
    until(cx, |cx| has_seen(&view, at, cx));
}

#[gpui::test]
fn what_was_read_for_another_run_is_not_marked(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let view = open(&shell, cx);
    let at = with_changes(&view, cx);
    fake.state().holds = Some("");
    change(&view, cx, |view, window, cx| {
        view.show_thing(at, window, cx);
        let shown = view.things()[at].evidence.first().map(Shown::from).unwrap();
        let mut attempt = Attempt::of(&view.read.as_ref().unwrap().details);
        attempt.run -= 1;
        view.note_seen(&shown, &attempt, window, cx);
    });
    assert!(!has_seen(&view, at, cx));
    fake.state().holds = None;
    until(cx, |cx| has_seen(&view, at, cx));
}

#[gpui::test]
fn what_is_shown_behind_another_app_is_marked_once_the_person_is_back(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let view = open(&shell, cx);
    let at = with_changes(&view, cx);
    cx.deactivate_window();
    change(&view, cx, |view, window, cx| {
        view.show_thing(at, window, cx);
    });
    until(cx, |cx| added(&view, cx).is_some());
    assert!(!has_seen(&view, at, cx));
    cx.update(|window, _| window.activate_window());
    until(cx, |cx| has_seen(&view, at, cx));
}

#[gpui::test]
fn a_late_answer_to_a_rejection_leaves_what_is_written_for_another_task(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let view = open(&shell, cx);
    fake.state().holds = Some("decide");
    let write = |text: &'static str, cx: &mut VisualTestContext| {
        change(&view, cx, |view, _, cx| {
            view.field.update(cx, |field, cx| field.set_text(text, cx));
        });
    };
    let text = |cx: &mut VisualTestContext| {
        change(&view, cx, |view, _, cx| {
            view.field.read(cx).text().to_owned()
        })
    };
    write("wrong in 1", cx);
    change(&view, cx, |view, window, cx| {
        view.reject(window, cx);
        view.go_to(key(2), window, cx);
    });
    assert_eq!(text(cx), "");
    until(cx, |cx| is_read(&view, cx));
    write("wrong in 2", cx);
    change(&view, cx, |view, _, cx| {
        assert!(!view.is_rejected(cx));
        assert!(Nook::read(cx).is_rejected(&key(1)));
    });
    fake.state().holds = None;
    until(cx, |cx| {
        cx.update(|_, cx| !Nook::read(cx).is_rejected(&key(1)))
    });
    assert_eq!(text(cx), "wrong in 2");
    change(&view, cx, |view, window, cx| {
        view.go_to(key(1), window, cx);
    });
    assert_eq!(text(cx), "");
}

#[gpui::test]
fn a_rejection_that_fails_keeps_its_text_for_its_task(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let view = open(&shell, cx);
    fake.state().fails = true;
    change(&view, cx, |view, window, cx| {
        view.field
            .update(cx, |field, cx| field.set_text("wrong in 1", cx));
        view.act(Do::Reject, window, cx);
        assert!(view.is_rejected(cx));
        view.go_to(key(2), window, cx);
    });
    until(cx, |cx| {
        cx.update(|_, cx| !Nook::read(cx).is_rejected(&key(1)))
    });
    change(&view, cx, |view, window, cx| {
        assert_eq!(view.field.read(cx).text(), "");
        view.go_to(key(1), window, cx);
        assert_eq!(view.field.read(cx).text(), "wrong in 1");
    });
}

#[gpui::test]
fn details_that_failed_are_read_again_with_the_next_news(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (_shell, _files, cx) = window(&fake, cx);
    fake.state().fails = true;
    let view = cx.update(|window, cx| cx.new(|cx| TaskWindow::new(key(1), false, window, cx)));
    let has_failed =
        |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).failure.is_some());
    until(cx, has_failed);
    fake.change(|state| state.fails = false);
    until(cx, |cx| is_read(&view, cx));
    assert!(!has_failed(cx));

    // What is there stays, with the failure above it.
    fake.change(|state| (state.run, state.fails) = (3, true));
    until(cx, has_failed);
    assert!(is_read(&view, cx));
    // It is not said about another task.
    fake.state().holds = Some("");
    change(&view, cx, |view, window, cx| {
        view.go_to(key(2), window, cx);
    });
    assert!(!has_failed(cx));
    fake.state().holds = None;
}

#[gpui::test]
fn an_open_note_is_kept_when_another_one_is_opened_and_none_is_on_a_commit(
    cx: &mut TestAppContext,
) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let view = open(&shell, cx);
    let notes = |cx: &mut VisualTestContext| {
        change(&view, cx, |view, _, cx| {
            let attempt = view.attempt().unwrap();
            let notes = Nook::read(cx).notes(&view.key, &attempt);
            let notes = notes.into_iter().map(|(_, text)| text);
            notes.collect::<Vec<_>>()
        })
    };
    let viewer = change(&view, cx, |view, _, _| view.viewer.clone());
    let show = |shown: Shown, cx: &mut VisualTestContext| {
        cx.update(|window, cx| viewer.update(cx, |viewer, cx| viewer.show(shown, window, cx)));
        until(cx, |cx| added(&view, cx).is_some());
    };
    let rows = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let viewer = viewer.read(cx);
            let Content::Patch(patch) = &viewer.content else {
                panic!("nothing is read");
            };
            let diff = super::Diff::new(patch.clone(), false, None);
            let rows = 0..viewer.count;
            rows.filter(|row| diff.place(*row).is_some())
                .collect::<Vec<_>>()
        })
    };
    let write = |row: usize, text: &'static str, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            viewer.update(cx, |viewer, cx| {
                viewer.write_on(row, window, cx);
                let field = viewer.writing.as_ref().map(|writing| writing.field.clone());
                let Some(field) = field else { return false };
                assert!(field.focus_handle(cx).is_focused(window));
                field.update(cx, |field, cx| field.set_text(text, cx));
                true
            })
        })
    };
    show(Shown::Changes, cx);
    let rows = rows(cx);
    assert!(write(rows[0], "first", cx));
    assert!(write(rows[1], "second", cx));
    assert!(shell.read_with(cx, crate::shell::Shell::has_text));
    assert!(notes(cx).contains(&"first".to_owned()));
    // So does another thing that is shown.
    let (hash, title) = ("c0ffee".to_owned(), "A commit".to_owned());
    show(Shown::Commit { hash, title }, cx);
    assert!(notes(cx).contains(&"second".to_owned()));
    assert!(!write(rows[0], "third", cx));
}

#[gpui::test]
fn a_log_is_read_again_only_until_its_step_has_ended(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let view = open(&shell, cx);
    let viewer = change(&view, cx, |view, _, _| view.viewer.clone());
    let show = |grows: bool, cx: &mut VisualTestContext| {
        let shown = Shown::Log {
            step: "agent".to_owned(),
            title: "Log of the agent".to_owned(),
            has_failed: false,
            grows,
        };
        cx.update(|window, cx| viewer.update(cx, |viewer, cx| viewer.show(shown, window, cx)));
    };
    let is_waiting = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let Content::Log(log) = &viewer.read(cx).content else {
                return false;
            };
            log.read.is_some()
        })
    };
    let count = || fake.count("log");
    let goes_on = |cx: &mut VisualTestContext| {
        let before = count();
        cx.executor().advance_clock(GROWS);
        cx.run_until_parked();
        // The answer can be there already.
        let has_asked = !is_waiting(cx) || count() > before;
        until(cx, is_waiting);
        has_asked && count() > before
    };
    show(true, cx);
    until(cx, is_waiting);
    assert!(goes_on(cx));
    show(false, cx);
    until(cx, is_waiting);
    assert!(!goes_on(cx));
}

#[gpui::test]
fn what_a_step_printed_last_is_read_also_if_it_ended_meanwhile(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let view = open(&shell, cx);
    let viewer = change(&view, cx, |view, _, _| view.viewer.clone());
    let show = |grows: bool, cx: &mut VisualTestContext| {
        let shown = Shown::Log {
            step: "agent".to_owned(),
            title: "Log of the agent".to_owned(),
            has_failed: false,
            grows,
        };
        cx.update(|window, cx| viewer.update(cx, |viewer, cx| viewer.show(shown, window, cx)));
    };
    (fake.state().log, fake.state().holds) = ("one\n", Some("log"));
    show(true, cx);
    until(cx, |_| fake.count("log") > 0);
    fake.state().log = "one\ntwo\n";
    show(false, cx);
    fake.state().holds = None;
    let count = |cx: &mut VisualTestContext| viewer.read_with(cx, |viewer, _| viewer.count);
    // Both streams have the same lines, each under its name.
    let fewest = 4;
    until(cx, |cx| count(cx) >= fewest);
}

#[gpui::test]
fn a_reason_is_looked_at_once_its_line_is_on_the_screen(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    // No line has room.
    cx.simulate_resize(size(px(900.), px(250.)));
    let view = open(&shell, cx);
    let at = with_changes(&view, cx);
    change(&view, cx, |view, window, cx| {
        view.show_thing(at, window, cx);
    });
    until(cx, |cx| added(&view, cx).is_some());
    cx.run_until_parked();
    assert!(!has_seen(&view, at, cx));
    cx.simulate_resize(size(px(900.), px(800.)));
    until(cx, |cx| has_seen(&view, at, cx));
}

#[gpui::test]
fn the_log_of_a_step_that_fails_is_shown_where_it_failed(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let view = open(&shell, cx);
    let viewer = change(&view, cx, |view, _, _| view.viewer.clone());
    let lines = "ok\n".repeat(200);
    let log = format!("{lines}error: it broke\n{lines}");
    fake.state().log = log.leak();
    let show = |has_failed: bool, cx: &mut VisualTestContext| {
        let shown = Shown::Log {
            step: "test".to_owned(),
            title: "Log of test".to_owned(),
            has_failed,
            grows: false,
        };
        cx.update(|window, cx| viewer.update(cx, |viewer, cx| viewer.show(shown, window, cx)));
    };
    let first = |cx: &mut VisualTestContext| {
        viewer.read_with(cx, |viewer, cx| viewer.lines.read(cx).first_visible())
    };
    show(false, cx);
    until(cx, |cx| viewer.read_with(cx, |viewer, _| viewer.is_shown));
    // Its end, which says how it went.
    assert!(first(cx) > 205);
    show(true, cx);
    assert!(!viewer.read_with(cx, |viewer, _| viewer.marked.is_some()));
    until(cx, |cx| {
        viewer.read_with(cx, |viewer, _| viewer.marked.is_some())
    });
    cx.run_until_parked();
    assert_eq!(
        first(cx),
        viewer.read_with(cx, |viewer, _| viewer.marked.unwrap()) - 3
    );
}
