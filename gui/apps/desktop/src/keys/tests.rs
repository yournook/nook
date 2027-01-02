use gpui::{Keystroke, TestAppContext};
use nook_app_model::nook_client::ui_settings::{Interface, Sequence, keys_of_the_app};

use super::*;

#[test]
fn the_app_has_each_action_that_it_shows_and_no_other() {
    for &action in KeyAction::ALL {
        let does = |window: &Window| does(action, *window).is_some();
        let has = Window::ALL.iter().any(does);
        assert_eq!(has, action.is_for(Interface::App), "{}", action.verb());
        for window in Window::ALL.iter().filter(|window| does(window)) {
            assert!(window.has(action), "{} {window}", action.verb());
        }
    }
}

/// As the keyboard sends it.
fn pressed(text: &str) -> Keystroke {
    Keystroke::parse(text.to_owned().leak()).unwrap()
}

#[test]
fn a_key_has_one_name_for_the_file_and_one_for_gpui() {
    let keys = ui_settings::Keys::default();
    let mut all: Vec<Sequence> = Vec::new();
    for window in Window::ALL {
        for &action in KeyAction::ALL {
            all.extend(keys.on(window).of(action));
        }
    }
    assert!(all.len() > 100);
    for keys in all {
        let name = of_gpui(keys);
        let read: Vec<_> = name.split(' ').map(|key| key_of(&pressed(key))).collect();
        assert_eq!(
            read,
            [Some(keys.first)]
                .into_iter()
                .chain(keys.then.map(Some))
                .collect::<Vec<_>>()
        );
    }
    for (pressed, named) in [
        ("shift-tab", "shift+tab"),
        ("shift-g", "G"),
        ("ctrl-alt-cmd-shift-g", "ctrl+alt+cmd+G"),
        ("escape", "esc"),
        ("space", "space"),
        ("f12", "f12"),
        ("-", "-"),
        ("cmd-,", "cmd+,"),
        ("pagedown", "pagedown"),
    ] {
        let key = key_of(&self::pressed(pressed)).unwrap();
        assert_eq!(key.to_string(), named);
        assert_eq!(key_of(&self::pressed(&of_gpui(key.into()))), Some(key));
    }
    let shift = Keystroke {
        key: "shift".to_owned(),
        ..Keystroke::default()
    };
    assert_eq!(key_of(&shift), None);
}

#[gpui::test]
fn each_key_of_the_app_with_cmd_does_something_and_is_in_the_list(cx: &mut TestAppContext) {
    cx.update(|cx| {
        bind(&ui_settings::Keys::default(), cx);
        let bound = cx.key_bindings();
        let bound = bound.borrow();
        let mut with_cmd: Vec<String> = { bound.bindings() }
            .filter_map(|binding| match binding.keystrokes() {
                [one] if one.modifiers().platform => Some(one.inner().clone()),
                _ => None,
            })
            .map(|key| key_of(&key).unwrap().to_string())
            .collect();
        with_cmd.sort();
        with_cmd.dedup();
        let mut listed: Vec<_> = keys_of_the_app().map(|it| it.0.to_owned()).into();
        listed.sort();
        // In a text, they move as everywhere on a Mac.
        let moves = |key: &String| {
            let name = key.rsplit('+').next().unwrap();
            ["left", "right", "up", "down", "backspace", "delete"].contains(&name)
        };
        with_cmd.retain(|key| !moves(key));
        assert_eq!(with_cmd, listed);
    });
}

#[test]
fn the_help_names_the_keys_in_use_and_leaves_out_what_has_none() {
    let all = |keys: &ui_settings::Keys| -> Vec<(String, &'static str)> {
        help(keys).into_iter().flat_map(|part| part.rows).collect()
    };
    let before = all(&ui_settings::Keys::default());
    assert!(before.contains(&("h, j, k, l".to_owned(), "Move between tasks")));
    assert!(before.contains(&("n, N".to_owned(), "Next and previous reason")));
    assert!(before.contains(&("i t, i p".to_owned(), "Talk to the agent, or to the lead")));
    let text = "[keys.board]\nusage = []\nmerge = \"ctrl+e\"\n";
    let look = ui_settings::Look::Text(text.to_owned());
    let (in_use, wrong) = ui_settings::InUse::begin(&look, Interface::App);
    assert_eq!(wrong, [""; 0]);
    let after = all(in_use.keys());
    assert!(after.contains(&("ctrl+e".to_owned(), "Merge")));
    assert!(!after.iter().any(|(_, does)| *does == "Usage"));
}
