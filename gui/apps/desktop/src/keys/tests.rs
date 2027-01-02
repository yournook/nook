use gpui::{KeyContext, Keystroke, Modifiers, TestAppContext, VisualTestContext};
use nook_app_model::nook_client::ui_settings::{Interface, KeyName, Sequence, keys_of_the_app};
use nook_app_model::nook_protocol::lead::LeadOf;
use nook_app_model::nook_protocol::task::TaskState;
use nook_app_model::{LeadKey, MachineId, Scope};

use super::*;
use crate::fake::{Fake, key, window};
use crate::screens::{self, decide::Asking};
use crate::settings::in_use;
use crate::shell;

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
        let listed = keys_of_the_app().map(|it| it.0.to_owned());
        let mut listed: Vec<_> = { listed.into_iter() }
            .filter(|key| key.contains("cmd"))
            .collect();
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

    // What the app does besides goes away with its key.
    let has = |all: &[(String, &str)], key: &str| all.iter().any(|(it, _)| it == key);
    assert!(has(&before, "w") && has(&before, "W"));
    let text = "[keys.details]\napprove = \"w\"\nfix = \"W x\"\n";
    let (in_use, _) =
        ui_settings::InUse::begin(&ui_settings::Look::Text(text.to_owned()), Interface::App);
    let after = all(in_use.keys());
    assert!(!has(&after, "w") && !has(&after, "W"), "{after:?}");
}

/// A wrong one would approve where the person rejects.
#[test]
fn each_verb_decides_what_it_says() {
    let verbs = [
        ("approve", Do::Approve),
        ("reject", Do::Reject),
        ("stop", Do::Stop),
        ("change", Do::Change),
        ("fix", Do::Fix),
        ("resume", Do::Resume),
        ("retry", Do::Retry),
        ("prompt", Do::EditPrompt),
        ("update", Do::Update),
        ("recheck", Do::Recheck),
        ("pull_request", Do::OpenPullRequest),
        ("merge", Do::Merge),
        ("hold_merge", Do::HoldMerge),
        ("close_pull_request", Do::ClosePullRequest),
        ("drop", Do::Drop),
        ("talk", Do::Talk),
        ("talk_to_task", Do::Talk),
    ];
    let mut found = Vec::new();
    for &action in KeyAction::ALL {
        for window in Window::ALL {
            let does = does(action, window);
            let act = { does.as_ref() }.and_then(|it| it.as_any().downcast_ref::<Act>());
            if let Some(Act(by)) = act {
                found.push((action.verb(), *by));
            }
        }
    }
    found.dedup();
    assert_eq!(found.len(), verbs.len());
    for verb in verbs {
        assert!(found.contains(&verb), "{verb:?}");
    }
}

type Opens = Box<dyn Fn(&mut gpui::Window, &mut App)>;

/// What the keys are for in each window, from the board on.
fn stacks(cx: &mut VisualTestContext) -> Vec<(Window, Vec<KeyContext>)> {
    let lead = LeadKey {
        machine: MachineId::this_computer(),
        of: LeadOf::Project("app".parse().unwrap()),
    };
    let all: [(Window, Opens); 7] = [
        (Window::Board, Box::new(|_, _| {})),
        (
            Window::Details,
            Box::new(|window, cx| screens::task::open(key(1), window, cx)),
        ),
        (
            Window::Closed,
            Box::new(|window, cx| screens::closed::open(Scope::All, window, cx)),
        ),
        (
            Window::Talk,
            Box::new(|window, cx| screens::talk::open(key(1), window, cx)),
        ),
        (
            Window::Lead,
            Box::new(move |window, cx| screens::talk::open_lead(lead.clone(), window, cx)),
        ),
        (
            Window::Terminal,
            Box::new(|window, cx| screens::talk::open_terminal(key(1).terminal(), window, cx)),
        ),
        (
            Window::Projects,
            Box::new(|window, cx| window.dispatch_action(Box::new(SwitchPlaces), cx)),
        ),
    ];
    let stacks = all.map(|(place, open)| {
        cx.update(|window, cx| open(window, cx));
        cx.run_until_parked();
        // An agent has the keys otherwise.
        cx.simulate_keystrokes("ctrl-g");
        cx.run_until_parked();
        let stack = cx.update(|window, _| window.context_stack());
        assert_eq!(window_of(&stack), Some(place), "{stack:?}");
        if place != Window::Board {
            cx.update(shell::close);
            cx.run_until_parked();
        }
        (place, stack)
    });
    stacks.into()
}

/// What the keys do there, the first one first, and whether another one can follow.
fn bound(keys: &[Keystroke], stack: &[KeyContext], cx: &App) -> (Vec<Box<dyn Action>>, bool) {
    let map = cx.key_bindings();
    let (found, waits) = map.borrow().bindings_for_input(keys, stack);
    let found = found.iter().map(|it| it.action().boxed_clone());
    (found.collect(), waits)
}

fn gpui_keys(keys: Sequence) -> Vec<Keystroke> {
    of_gpui(keys).split(' ').map(pressed).collect()
}

#[gpui::test]
fn each_key_reaches_its_action_in_its_own_window(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    for (window, stack) in stacks(cx) {
        cx.update(|_, cx| {
            let keys = in_use(cx).keys().on(window);
            let mut seen: Vec<Sequence> = Vec::new();
            for &action in KeyAction::ALL {
                let Some(wanted) = does(action, window) else {
                    continue;
                };
                for &keys in keys.of(action) {
                    // The first one in the table counts.
                    if seen.contains(&keys) {
                        continue;
                    }
                    seen.push(keys);
                    let (found, _) = bound(&gpui_keys(keys), &stack, cx);
                    let is_it = found.first().is_some_and(|it| it.partial_eq(&*wanted));
                    assert!(is_it, "{keys} {window}: {}", action.verb());
                }
            }
            assert!(seen.len() > 5, "{window}");
        });
    }
}

/// Everything that a keyboard has, as the app hears it.
fn candidates() -> Vec<ui_settings::Key> {
    let chars = (b'!'..=b'~').filter(|it| !it.is_ascii_uppercase());
    let chars = chars.map(|it| char::from(it).to_string());
    let names = [
        "space",
        "enter",
        "tab",
        "escape",
        "backspace",
        "delete",
        "insert",
        "home",
        "end",
        "pageup",
        "pagedown",
        "up",
        "down",
        "left",
        "right",
    ];
    let names = names.map(str::to_owned).into_iter();
    let all = chars
        .chain(names)
        .chain((1..=12).map(|it| format!("f{it}")));
    let all: Vec<_> = all.collect();
    let mut keys = Vec::new();
    for held in 0..16_u8 {
        let modifiers = Modifiers {
            control: held & 1 != 0,
            alt: held & 2 != 0,
            shift: held & 4 != 0,
            platform: held & 8 != 0,
            function: false,
        };
        for key in &all {
            let is_character = key.len() == 1 && !key.as_bytes()[0].is_ascii_lowercase();
            if modifiers.shift && is_character {
                continue;
            }
            let pressed = Keystroke {
                modifiers,
                key: key.clone(),
                ..Keystroke::default()
            };
            keys.extend(key_of(&pressed));
        }
    }
    keys
}

/// Otherwise the window for the settings takes a key that does nothing, or something else.
#[gpui::test]
fn every_key_that_the_app_takes_reaches_its_action(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let stacks = stacks(cx);
    let candidates = candidates();
    assert!(candidates.len() > 1000);
    for (window, action) in [
        (Window::Board, KeyAction::Approve),
        (Window::Details, KeyAction::Approve),
        (Window::Closed, KeyAction::Approve),
        (Window::Talk, KeyAction::Approve),
        (Window::Lead, KeyAction::Clear),
        (Window::Terminal, KeyAction::CloseTerminal),
        (Window::Projects, KeyAction::Fold),
    ] {
        let name = KeyName { window, action };
        let verb = action.verb();
        // For only the app, which takes more than a terminal sends.
        let begin = |keys: &str| {
            let text = format!("[gui.keys.{}]\n{verb} = {keys}\n", window.name());
            let look = ui_settings::Look::Text(text);
            let new = ui_settings::InUse::new(Interface::App);
            ui_settings::Settings::new(&look, &new)
        };
        let settings = begin("\"f12\"");
        assert_eq!(settings.wrong(), [""; 0]);
        let (mut alone, mut after) = (Vec::new(), Vec::new());
        for &key in &candidates {
            use ui_settings::Pressed;
            let second = Sequence {
                first: key_of(&pressed("f12")).unwrap(),
                then: Some(key),
            };
            if !matches!(settings.press(name, second, false), Pressed::Not(_)) {
                after.push(second);
            }
            // What another action has would go away from there.
            if let Pressed::Free(_) = settings.press(name, key.into(), false) {
                alone.push(Sequence::from(key));
            }
        }
        assert!(alone.len() > 800 && after.len() > 1000, "{window}");
        for keys in [alone, after] {
            let written: Vec<_> = keys
                .iter()
                .map(|it| format!("{:?}", it.to_string()))
                .collect();
            let settings = begin(&format!("[{}]", written.join(", ")));
            assert_eq!(settings.wrong(), [""; 0]);
            cx.update(|_, cx| bind(settings.in_use().keys(), cx));
            for (place, stack) in &stacks {
                // A line for all windows is for each of them.
                let is_there = *place == window || window == Window::Board;
                let Some(wanted) = does(action, *place).filter(|_| is_there) else {
                    continue;
                };
                let wrong: Vec<_> = cx.update(|_, cx| {
                    let reaches = |keys: &&Sequence| {
                        let (found, waits) = bound(&gpui_keys(**keys), stack, cx);
                        let mut found = found.iter();
                        // While the agent is there, this gives the key to what comes after it, and
                        // once it is gone, the other way round.
                        let is_it = if *place == Window::Talk {
                            found.any(|it| it.partial_eq(&*wanted))
                        } else {
                            found.next().is_some_and(|it| it.partial_eq(&*wanted))
                        };
                        !waits && is_it
                    };
                    let wrong = keys.iter().filter(|keys| !reaches(keys));
                    wrong.map(ToString::to_string).collect()
                });
                assert_eq!(wrong, [""; 0], "{window} {place}");
            }
        }
    }
}

/// GPUI waits for the second key without an end only if the first one does nothing alone.
#[gpui::test]
fn two_keys_can_begin_with_what_the_app_has_besides(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let stacks = stacks(cx);
    let first_keys = ["w", "shift-w", "pageup", "pagedown"];
    let text = "[gui.keys.details]\napprove = [\"w a\", \"W a\", \"pageup a\", \"pagedown a\"]\n";
    let look = ui_settings::Look::Text(text.to_owned());
    let (in_use, wrong) = ui_settings::InUse::begin(&look, Interface::App);
    assert_eq!(wrong, [""; 0]);
    let is_free = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let (_, stack) = { stacks.iter() }
                .find(|(place, _)| *place == Window::Details)
                .unwrap();
            first_keys.map(|key| bound(&[pressed(key)], stack, cx).0.is_empty())
        })
    };
    assert_eq!(is_free(cx), [false; 4]);
    cx.update(|_, cx| bind(in_use.keys(), cx));
    assert_eq!(is_free(cx), [true; 4]);
}

/// That of the details is beside its other tests.
#[gpui::test]
fn a_key_decides_in_the_list_of_closed_tasks_and_in_a_conversation(cx: &mut TestAppContext) {
    for (state, action, by, is_talk) in [
        (TaskState::Dropped, KeyAction::Retry, Do::Retry, false),
        (TaskState::NeedsReview, KeyAction::Drop, Do::Drop, true),
        (TaskState::Running, KeyAction::Stop, Do::Stop, true),
    ] {
        let fake = Fake::new();
        fake.state().phase = state;
        let mut app = cx.new_app();
        let (shell, _files, cx) = window(&fake, &mut app);
        cx.update(|window, cx| {
            if is_talk {
                screens::talk::open(key(1), window, cx);
            } else {
                screens::closed::open(Scope::All, window, cx);
            }
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-g");
        cx.run_until_parked();
        let keys = cx.update(|_, cx| in_use(cx).keys().of(action)[0]);
        cx.simulate_keystrokes(&of_gpui(keys));
        cx.run_until_parked();
        let asks = shell.read_with(cx, |shell, _| shell.front::<Asking>());
        let asks = asks.unwrap_or_else(|| panic!("{keys} asks nothing"));
        assert_eq!(asks.read_with(cx, |asks, _| asks.by), by);
    }
}
