use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use nook_app_model::LocalDaemon;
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
    press("G k k k", cx);
    press("enter", cx);
    until(cx, |cx| {
        cx.update(|_, cx| !settings::is_on(Setting::Motion, cx))
    });
    let text = read(&home);
    assert!(text.starts_with("# mine\n"), "{text}");
    assert!(text.contains("language = \"ja\"") && text.contains("motion = false"));
}

/// It is in another file, and the one of the app stays as it is.
#[gpui::test]
fn nook_merges_by_itself_once_the_person_turns_it_on(cx: &mut TestAppContext) {
    let (_shell, _view, [home, _files], cx) = opened("# mine\n", cx);
    let now = |cx: &mut VisualTestContext| cx.update(|_, cx| merges(cx));
    until(cx, |cx| now(cx) == Some(Ok(false)));
    later(cx);
    press("G k", cx);
    press("enter", cx);
    until(cx, |cx| now(cx) == Some(Ok(true)));
    let file = own_settings(&home);
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(text, "[pull_request]\nauto_merge = true\n");
    assert_eq!(read(&home), "# mine\n");

    // Somebody else has written something that nobody can read, and nook does not touch it.
    std::fs::write(&file, "[pull_request\n").unwrap();
    press("q cmd-,", cx);
    until(cx, |cx| matches!(now(cx), Some(Err(_))));
    later(cx);
    press("G k", cx);
    press("enter", cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "[pull_request\n");
    assert!(cx.update(|_, cx| settings::problem(cx).is_none()));
}

/// While the window is open, the file can get a mistake.
#[gpui::test]
fn a_switch_that_cannot_be_written_says_why(cx: &mut TestAppContext) {
    let (_shell, _view, [home, _files], cx) = opened("", cx);
    until(cx, |cx| cx.update(|_, cx| merges(cx).is_some()));
    std::fs::write(own_settings(&home), "[pull_request\n").unwrap();
    later(cx);
    press("G k enter", cx);
    until(cx, |cx| cx.update(|_, cx| settings::problem(cx).is_some()));
    let why = cx.update(|_, cx| settings::problem(cx).unwrap().to_owned());
    assert!(why.starts_with("~/.nook/nook.toml has a mistake."), "{why}");
    assert_eq!(cx.update(|_, cx| merges(cx)), Some(Ok(false)));
}

fn merges(cx: &App) -> Option<Result<bool, String>> {
    let now = settings::switch(Switch::AutoMerge, cx)?;
    Some(now.as_ref().map(|now| now.is_on).map_err(Clone::clone))
}

/// Of the nook that is installed in this home, and not of the app.
#[gpui::test]
fn the_daemon_starts_at_login_once_the_person_turns_it_on(cx: &mut TestAppContext) {
    let (_shell, _view, [home, _files], cx) = opened("", cx);
    let now = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| settings::switch(Switch::AtLogin, cx).cloned())
    };
    until(cx, |cx| now(cx).is_some());
    let why = now(cx).unwrap().unwrap_err();
    assert_eq!(why, "nook is not installed; install it, and try again");
    let program = home.path().join("nook");
    std::fs::write(&program, "").unwrap();
    press("q cmd-,", cx);
    until(cx, |cx| now(cx).is_some_and(|now| now.is_ok()));
    for is_on in [true, false] {
        later(cx);
        press("G k k enter", cx);
        until(cx, |cx| now(cx).unwrap().unwrap().is_on == is_on);
        let agents = home.path().join("Library/LaunchAgents");
        let file = agents.join("dev.yournook.nook.daemon.plist");
        assert_eq!(file.exists(), is_on);
    }
}

fn own_settings(home: &TempDir) -> std::path::PathBuf {
    LocalDaemon::new(home.path()).nook().config_file()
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

/// A letter for the search would be the key of something else.
#[gpui::test]
fn a_key_that_is_awaited_is_not_taken_from_the_search(cx: &mut TestAppContext) {
    let (_shell, view, [home, _files], cx) = opened("# mine\n", cx);
    choose(KeyAction::Usage, &view, cx);
    press("enter", cx);
    assert!(view.read_with(cx, |view, _| view.over.is_some()));
    // As a click into the field.
    cx.update(|window, cx| {
        let field = view.read(cx).find.focus_handle(cx);
        window.focus(&field, cx);
    });
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.over.is_none()));
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            view.wait_for_a_key(KeyAction::Usage.into(), false);
        });
    });
    cx.simulate_input("z");
    cx.run_until_parked();
    let (text, is_over) = view.read_with(cx, |view, cx| {
        (view.find.read(cx).text().to_owned(), view.over.is_none())
    });
    assert_eq!((&*text, is_over), ("z", true));
    assert_eq!(read(&home), "# mine\n");
}

#[gpui::test]
fn nobody_agrees_to_a_question_whose_row_the_search_has_hidden(cx: &mut TestAppContext) {
    let (_shell, view, [home, _files], cx) = opened("", cx);
    choose(KeyAction::Usage, &view, cx);
    press("enter v", cx);
    assert!(view.read_with(cx, |view, _| matches!(view.over, Some(Over::Taken { .. }))));
    cx.update(|_, cx| {
        let find = view.read(cx).find.clone();
        find.update(cx, |find, cx| find.set_text("approve", cx));
    });
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.over.is_none()));
    later(cx);
    press("enter", cx);
    assert_eq!(read(&home), "");
}

#[gpui::test]
fn what_cannot_be_shown_before_says_why_until_the_person_goes_on(cx: &mut TestAppContext) {
    let text = "[keys.board]\ntalk = \"w\"\n[tui.keys.board]\nfix = \"i\"\n";
    let (_shell, view, [home, _files], cx) = opened(text, cx);
    let problem = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| settings::problem(cx).map(ToOwned::to_owned))
    };
    press("shift-tab G enter", cx);
    assert!(view.read_with(cx, |view, _| view.over.is_none()));
    let why = problem(cx).expect("it says why");
    assert!(why.contains("keys.board.fix"), "{why}");
    later(cx);
    press("g enter", cx);
    assert_eq!(problem(cx), None);
    assert_eq!(read(&home), text);
}

#[gpui::test]
fn the_window_has_the_keys_of_the_one_in_the_terminal(cx: &mut TestAppContext) {
    let (_shell, view, [home, _files], cx) = opened("", cx);
    let at = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| (view.part, view.at));
    press("h", cx);
    assert_eq!(at(cx), (Part::Keys, 0));
    for (keys, wanted) in [
        ("pagedown", 10),
        ("ctrl-d", 20),
        ("pageup", 10),
        ("ctrl-u", 0),
    ] {
        press(keys, cx);
        assert_eq!(at(cx), (Part::Keys, wanted), "{keys}");
    }
    press("l l", cx);
    assert_eq!(at(cx), (Part::Notifications, 0));
    press("space", cx);
    until(cx, |cx| {
        cx.update(|_, cx| !settings::is_on(Setting::Desktop, cx))
    });
    // Held, it would turn on and off.
    press("space space", cx);
    assert!(read(&home).contains("desktop = false"));
    press("o", cx);
    until(cx, |_| read(&home).contains("[gui.notify]"));

    choose(KeyAction::Usage, &view, cx);
    press("+", cx);
    // Held, it is no key for the action.
    press("+", cx);
    press("x", cx);
    has_keys(KeyAction::Usage, &["u", "x"], cx);
    press("d", cx);
    has_keys(KeyAction::Usage, &["u"], cx);
    press("d", cx);
    assert!(view.read_with(cx, |view, _| view.over.is_none()));
}

#[gpui::test]
fn a_long_list_of_what_would_change_moves_with_the_keys(cx: &mut TestAppContext) {
    let all = KeyAction::ALL.iter().enumerate();
    let all = all.filter(|(_, action)| action.verb() != "talk");
    let lines = all.map(|(at, action)| format!("{} = \"f9 {}\"\n", action.verb(), letter(at)));
    let text = format!("[gui.keys.board]\n{}", lines.collect::<String>());
    let (_shell, view, _homes, cx) = opened(&text, cx);
    let offset = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| view.shown.offset().y);
    press("h G enter", cx);
    assert_eq!(offset(cx), px(0.));
    press("j", cx);
    assert_eq!(offset(cx), px(-DIFFERS));
    press("G", cx);
    let most = view.read_with(cx, |view, _| view.shown.max_offset().y);
    assert!(most > px(DIFFERS) * 10.);
    assert_eq!(offset(cx), -most);
    press("pageup", cx);
    assert_eq!(offset(cx), px(DIFFERS) * 10. - most);
    press("g", cx);
    assert_eq!(offset(cx), px(0.));
}

/// A key of its own for each.
fn letter(at: usize) -> char {
    {
        ('a'..='z')
            .chain('A'..='Z')
            .chain("!#$%&()*:;<=>@^_{|}~".chars())
    }
    .nth(at)
    .unwrap()
}

#[gpui::test]
fn without_the_file_the_settings_in_use_stay_on_the_screen(cx: &mut TestAppContext) {
    let text = "[notify]\nsound = false\n[screen]\nmotion = false\n";
    let (_shell, view, [home, _files], cx) = opened(text, cx);
    write(&home, "");
    until(cx, |cx| {
        view.read_with(cx, |view, _| !view.settings.wrong().is_empty())
    });
    let value = |setting, cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| view.settings.in_use().is_on(setting))
    };
    assert!(!value(Setting::Sound, cx));
    press("tab j enter", cx);
    until(cx, |cx| value(Setting::Sound, cx));
    assert!(!value(Setting::Motion, cx));
    assert!(read(&home).contains("motion = false"));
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
    assert_eq!(rows.len(), keys_of_the_app().len() - 16);
}
