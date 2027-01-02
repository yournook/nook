use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use nook_app_model::nook_client::ui_settings::KeyAction;
use nook_words::Language;
use tempfile::TempDir;

use super::*;
use crate::fake::{Fake, until, window as window_of};
use crate::settings::in_use;
use crate::settings::tests::{read, with_file, write};

fn press(keys: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

/// Long enough to read a question, and for an enter that is another one.
fn later(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_secs(3));
}

fn view(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Entity<SettingsWindow> {
    shell
        .read_with(cx, |shell, _| shell.front::<SettingsWindow>())
        .expect("the settings are in front")
}

/// Opened with its key, over a file with this.
fn opened<'a>(
    text: &str,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Shell>,
    Entity<SettingsWindow>,
    [TempDir; 2],
    &'a mut VisualTestContext,
) {
    let (shell, files, cx) = window_of(&Fake::new(), cx);
    let home = with_file(text, cx);
    press("cmd-,", cx);
    let view = view(&shell, cx);
    (shell, view, [home, files], cx)
}

/// Shows the keys, and chooses the row of this action for all windows.
fn choose(action: KeyAction, view: &Entity<SettingsWindow>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| view.update(cx, |view, cx| view.show(Part::Keys, window, cx)));
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let wanted = What::Keys(action.into());
            let items = view.items(cx);
            let is_it = |item: &Item| matches!(item, Item::Row(row) if row.what == wanted);
            view.choose(items.iter().position(is_it).unwrap(), cx);
        });
    });
    cx.run_until_parked();
}

fn keys_of(action: KeyAction, cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|_, cx| {
        let keys = in_use(cx).keys().of(action).iter();
        keys.map(ToString::to_string).collect()
    })
}

fn has_keys(action: KeyAction, keys: &[&str], cx: &mut VisualTestContext) {
    until(cx, |cx| keys_of(action, cx) == keys);
}

#[gpui::test]
fn a_switch_turns_and_what_has_choices_opens_them(cx: &mut TestAppContext) {
    let (shell, view, [home, _files], cx) = opened("# mine\n", cx);
    // The language is the first row.
    press("enter", cx);
    assert!(shell.read_with(cx, |shell, _| shell.front::<Menu>().is_some()));
    later(cx);
    press("down down enter", cx);
    until(cx, |cx| {
        cx.update(|_, cx| in_use(cx).language()) == Some(Language::Japanese)
    });
    assert_eq!(super::tests::view(&shell, cx), view);

    later(cx);
    press("G k", cx);
    press("enter", cx);
    until(cx, |cx| {
        cx.update(|_, cx| !settings::is_on(Setting::Motion, cx))
    });
    let text = read(&home);
    assert!(text.starts_with("# mine\n"), "{text}");
    assert!(text.contains("language = \"ja\"") && text.contains("motion = false"));
}

#[gpui::test]
fn the_parts_come_one_after_the_other(cx: &mut TestAppContext) {
    let (shell, view, _homes, cx) = opened("", cx);
    let part = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| view.part);
    press("tab", cx);
    assert_eq!(part(cx), Part::Notifications);
    press("left left", cx);
    assert_eq!(part(cx), Part::Keys);
    press("right", cx);
    assert_eq!(part(cx), Part::General);
    press("q", cx);
    assert!(shell.read_with(cx, |shell, _| shell.is_board_in_front()));
}

#[gpui::test]
fn the_next_key_is_for_the_action_and_does_nothing_else(cx: &mut TestAppContext) {
    let (shell, view, [home, _files], cx) = opened("", cx);
    choose(KeyAction::Usage, &view, cx);
    press("enter", cx);
    // Held, it comes again, and is no key for the action.
    later(cx);
    press("enter", cx);
    press("escape", cx);
    assert_eq!(super::tests::view(&shell, cx), view);
    assert_eq!(keys_of(KeyAction::Usage, cx), ["u"]);

    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            view.wait_for_a_key(KeyAction::Usage.into(), false);
        });
    });
    press("ctrl-y", cx);
    has_keys(KeyAction::Usage, &["ctrl+y"], cx);
    assert!(read(&home).contains("usage = \"ctrl+y\""));
    // One more, which does it too.
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            view.wait_for_a_key(KeyAction::Usage.into(), true);
        });
    });
    press("Y", cx);
    has_keys(KeyAction::Usage, &["ctrl+y", "Y"], cx);
}

#[gpui::test]
fn a_taken_key_goes_over_only_if_the_person_agrees(cx: &mut TestAppContext) {
    let (_shell, view, _homes, cx) = opened("", cx);
    let wait = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.wait_for_a_key(KeyAction::Usage.into(), false);
                cx.notify();
            });
        });
        press("v", cx);
        let says = view.read_with(cx, |view, _| match &view.over {
            Some(Over::Taken { says, .. }) => says.clone(),
            _ => panic!("the key is free"),
        });
        assert_eq!(says, "It is the key for: the closed tasks");
    };
    choose(KeyAction::Usage, &view, cx);
    wait(cx);
    // Nobody can have read it yet.
    press("enter", cx);
    press("escape", cx);
    assert_eq!(keys_of(KeyAction::Closed, cx), ["v"]);

    wait(cx);
    later(cx);
    press("enter", cx);
    has_keys(KeyAction::Usage, &["v"], cx);
    assert_eq!(keys_of(KeyAction::Closed, cx), [""; 0]);

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.press_or_default(KeyAction::Closed.into(), false, cx);
        });
    });
    press("escape", cx);
    assert_eq!(keys_of(KeyAction::Usage, cx), ["v"]);
}

#[gpui::test]
fn a_key_that_cannot_be_says_why_and_waits_for_another(cx: &mut TestAppContext) {
    let (_shell, view, _homes, cx) = opened("", cx);
    choose(KeyAction::Usage, &view, cx);
    press("enter", cx);
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").unwrap(),
    });
    press("5", cx);
    let refused = view.read_with(cx, |view, _| match &view.over {
        Some(Over::Press { refused, .. }) => refused.clone(),
        _ => None,
    });
    assert!(refused.is_some());
    press("ctrl-t", cx);
    has_keys(KeyAction::Usage, &["ctrl+t"], cx);
}

#[gpui::test]
fn two_keys_are_pressed_one_after_the_other(cx: &mut TestAppContext) {
    let (_shell, view, _homes, cx) = opened("", cx);
    choose(KeyAction::TalkToGroup, &view, cx);
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            view.wait_for_a_key(KeyAction::TalkToGroup.into(), false);
        });
    });
    press("i", cx);
    press("z", cx);
    has_keys(KeyAction::TalkToGroup, &["i z"], cx);
}

#[gpui::test]
fn a_row_says_what_the_terminal_has_and_gives_it_the_same(cx: &mut TestAppContext) {
    let text = "[tui.notify]\nsound = false\n";
    let (_shell, view, [home, _files], cx) = opened(text, cx);
    let row = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| {
            view.settings.row(What::Setting(Setting::Sound))
        })
    };
    assert_eq!(row(cx).other.as_deref(), Some("Terminal: Off"));
    let change = row(cx).for_one_or_both().unwrap();
    cx.update(|_, cx| settings::change(change, cx));
    until(cx, |cx| row(cx).other.is_none());
    assert!(!read(&home).contains("sound = false"));
}

#[gpui::test]
fn taking_over_shows_everything_first(cx: &mut TestAppContext) {
    let text = "[tui.notify]\nsound = false\n[tui.keys.board]\nusage = \"x\"\n";
    let (_shell, view, [home, _files], cx) = opened(text, cx);
    press("G", cx);
    press("enter", cx);
    let shown = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| match &view.over {
            Some(Over::Shows { differs, .. }) => {
                differs.iter().map(|it| it.name.clone()).collect::<Vec<_>>()
            }
            _ => Vec::new(),
        })
    };
    assert_eq!(shown(cx), ["Sound", "The usage of your plan"]);
    // Something else is there to agree to now.
    write(&home, "[tui.notify]\nsound = false\n");
    until(cx, |cx| shown(cx) == ["Sound"]);
    cx.update(|window, cx| view.update(cx, |view, cx| view.confirm(window, cx)));
    assert_eq!(shown(cx), ["Sound"]);
    later(cx);
    press("enter", cx);
    until(cx, |cx| {
        cx.update(|_, cx| !settings::is_on(Setting::Sound, cx))
    });

    later(cx);
    press("enter", cx);
    let differs = view.read_with(cx, |view, _| match &view.over {
        Some(Over::Shows { differs, .. }) => Some(differs.len()),
        _ => None,
    });
    assert_eq!(differs, Some(0));
    press("escape", cx);
    assert!(view.read_with(cx, |view, _| view.over.is_none()));
}

#[gpui::test]
fn an_action_is_found_by_its_name_and_by_its_key(cx: &mut TestAppContext) {
    let (shell, view, _homes, cx) = opened("", cx);
    let names = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let items = view.read(cx).items(cx).into_iter();
            let names = items.map(|item| match item {
                Item::Row(row) => row.name,
                _ => "…".to_owned(),
            });
            names.collect::<Vec<_>>()
        })
    };
    press("/", cx);
    cx.simulate_input("usage");
    assert_eq!(names(cx), ["The usage of your plan"]);
    // First the field is empty again, and then the window closes.
    press("escape", cx);
    assert!(names(cx).len() > 40);
    press("cmd-f", cx);
    cx.simulate_input("V");
    press("enter", cx);
    assert!(names(cx).contains(&"Update nook, or look for a new version".to_owned()));
    later(cx);
    press("escape escape", cx);
    assert!(shell.read_with(cx, |shell, _| shell.is_board_in_front()));
}

#[gpui::test]
fn what_is_wrong_in_the_file_is_above_the_settings(cx: &mut TestAppContext) {
    let (_shell, view, [home, _files], cx) = opened("[notify]\nsuond = false\n", cx);
    let wrong =
        |cx: &mut VisualTestContext| view.read_with(cx, |view, _| view.settings.wrong().to_vec());
    assert!(wrong(cx)[0].starts_with("~/.nook/ui.toml, line 2: "));
    write(&home, "[notify]\nsound = false\n");
    until(cx, |cx| wrong(cx).is_empty());
}

#[test]
fn keys_that_do_the_same_are_one_row() {
    let rows = fixed();
    let has = |keys: &str, does: &str| rows.iter().any(|row| row.0 == keys && row.1 == does);
    assert!(has(
        "cmd+1 … cmd+9",
        "go to the project or group with the number"
    ));
    assert!(has("cmd+n", "a new task"));
    assert_eq!(rows.len(), keys_of_the_app().len() - 8);
}
