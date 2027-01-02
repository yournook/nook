use gpui::{Entity, TestAppContext, VisualTestContext, WindowVisibility};
use nook_app_model::Scope;
use nook_app_model::nook_protocol::task::TaskState;
use nook_words::{Language, with_language};

use super::*;
use crate::fake::{Fake, key_in, until, window as window_of};

use crate::screens::task::TaskWindow;

fn press(keys: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn rows(cx: &mut VisualTestContext) -> Vec<(Entry, Row)> {
    cx.update(|_, cx| list(cx))
}

fn click(entry: Entry, cx: &mut VisualTestContext) {
    cx.update(|_, cx| choose(entry, cx));
    cx.run_until_parked();
}

fn is_open<V: 'static>(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> bool {
    shell.read_with(cx, |shell, _| shell.front::<V>().is_some())
}

#[gpui::test]
fn the_menu_lists_what_needs_the_person(cx: &mut TestAppContext) {
    let fake = Fake::new();
    fake.state().titles = [
        "one\u{1b}[31m\nand more",
        "A title of more than sixty letters is cut, so the menu stays small",
    ];
    let (_shell, _files, cx) = window_of(&fake, cx);
    let rows = rows(cx);
    let entries: Vec<_> = rows.iter().map(|(entry, _)| entry.clone()).collect();
    let waiting = cx.update(|_, cx| Nook::read(cx).snapshot().waiting());
    assert_eq!(waiting.len(), 4);
    let tasks = waiting.into_iter().map(Entry::Task);
    let rest = [Entry::NewTask, Entry::Window, Entry::Quit];
    assert_eq!(entries, tasks.chain(rest).collect::<Vec<_>>());

    let titles: Vec<_> = rows.iter().map(|(_, row)| row.title.as_str()).collect();
    let one = titles[..4].iter().find(|title| title.starts_with("one"));
    assert!(!one.unwrap().contains(char::is_control));
    let cut = "A title of more than sixty letters is cut, so the menu stays…";
    assert!(titles[..4].contains(&cut));
    assert_eq!(titles[4..], ["New task", "Open nook", "Quit nook"]);
    // It is asked for anew each time it opens.
    let in_german = with_language(Language::German, || self::rows(cx));
    assert_eq!(in_german[6].1.title, "nook beenden");
    let Entry::Task(key) = entries[0].clone() else {
        panic!("no task is first");
    };
    let reason = cx.update(|_, cx| {
        let nook = Nook::read(cx);
        Card::of(nook.snapshot().task(&key).unwrap(), nook.now()).reason
    });
    assert_ne!(reason, "");
    assert_eq!(rows[0].1.about, short(&reason));
    let parts: Vec<_> = rows.iter().map(|(_, row)| row.begins_part).collect();
    assert_eq!(parts, [false, false, false, false, true, false, true]);
}

#[gpui::test]
fn the_menu_lists_eight_tasks_at_most_and_no_line_above_the_first_row(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (_shell, _files, cx) = window_of(&fake, cx);
    let count = |cx: &mut VisualTestContext| {
        let rows = rows(cx);
        assert!(!rows[0].1.begins_part);
        let is_task = |(entry, _): &&(Entry, Row)| matches!(entry, Entry::Task(_));
        rows.iter().filter(is_task).count()
    };
    fake.change(|state| state.more = 10);
    until(cx, |cx| {
        cx.update(|_, cx| Nook::read(cx).snapshot().needs_you()) == 14
    });
    assert_eq!(count(cx), MOST);
    fake.change(|state| {
        state.more = 0;
        let all = [("app", 1), ("app", 2), ("web", 1), ("web", 2)];
        let all = all.map(|(project, task)| key_in(project, task));
        state.decided = all
            .map(|key| ((key.project, key.task), TaskState::Passed))
            .into();
    });
    until(cx, |cx| count(cx) == 0);
}

#[test]
fn nothing_is_beside_the_mark_if_nothing_needs_the_person() {
    assert_eq!([says(0), says(1), says(12)], ["", "1", "12"]);
}

#[gpui::test]
fn a_click_opens_the_task_or_a_new_one(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window_of(&Fake::new(), cx);
    click(Entry::Task(key_in("web", 2)), cx);
    assert!(is_open::<TaskWindow>(&shell, cx));
    shell.read_with(cx, |shell, _| {
        assert_eq!(shell.scope(), &Scope::Project("web".parse().unwrap()));
        assert_eq!(shell.chosen(), Some(&key_in("web", 2)));
    });
    press("escape", cx);
    click(Entry::NewTask, cx);
    assert!(is_open::<NewTaskDialog>(&shell, cx));
    // The one that is open is enough.
    click(Entry::NewTask, cx);
    press("escape", cx);
    assert!(shell.read_with(cx, |shell, _| shell.is_board_in_front()));
}

#[gpui::test]
fn a_closed_window_is_only_away_and_keeps_what_was_written(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window_of(&Fake::new(), cx);
    let windows = |cx: &mut VisualTestContext| cx.update(|_, cx| cx.windows().len());
    press("enter", cx);
    assert!(is_open::<TaskWindow>(&shell, cx));
    press("cmd-w", cx);
    assert_eq!(windows(cx), 1);
    assert!(shell.read_with(cx, |shell, _| shell.is_board_in_front()));

    press("enter cmd-n", cx);
    cx.simulate_input("Write this");
    assert!(!cx.simulate_close());
    cx.run_until_parked();
    assert_eq!(windows(cx), 1);
    click(Entry::Window, cx);
    assert!(is_open::<NewTaskDialog>(&shell, cx));
    cx.simulate_input(" down");
    // Only that is left.
    let text = shell.read_with(cx, |shell, cx| {
        let dialog = shell.front::<NewTaskDialog>().unwrap();
        dialog.read(cx).text.read(cx).text().to_owned()
    });
    assert_eq!(text, "Write this down");
    press("escape", cx);
    assert!(shell.read_with(cx, |shell, _| shell.is_board_in_front()));
}

#[gpui::test]
fn without_the_menu_bar_the_app_ends_with_its_window(cx: &mut TestAppContext) {
    let (_shell, files, cx) = window_of(&Fake::new(), cx);
    let start = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            start(files.path(), cx);
            keeps(cx)
        })
    };
    assert!(start(cx));
    cx.update(|_, cx| keep(false, cx).unwrap());
    assert!(!start(cx));
    // The red button.
    assert!(cx.simulate_close());
    press("cmd-w", cx);
    assert_eq!(cx.windows().len(), 0);
}

#[gpui::test]
fn what_fails_without_a_window_is_told_and_waits_in_its_dialog(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window_of(&fake, cx);
    cx.update(|_, cx| cx.set_app_identity("dev.yournook.nook.test", "nook"));
    press("cmd-n", cx);
    cx.simulate_input("Write this");
    fake.state().holds = Some("run");
    press("cmd-enter", cx);
    until(cx, |_| fake.count("run") > 0);
    press("cmd-w", cx);
    cx.simulate_visibility_change(WindowVisibility::Hidden);
    fake.state().fails = true;
    fake.state().holds = None;
    until(cx, |cx| cx.cx.shown_system_notifications().len() == 1);
    let told = cx.cx.shown_system_notifications().remove(0);
    assert!(told.body.contains("disk is full"), "{told:?}");
    assert!(is_open::<NewTaskDialog>(&shell, cx));
}
