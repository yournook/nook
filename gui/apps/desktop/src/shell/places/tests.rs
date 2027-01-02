use gpui::{Entity, TestAppContext, VisualTestContext};

use super::*;
use crate::fake::{Fake, window};
use crate::shell::tests::said;

/// The group `shop` has `app` and `web`, so they are 11 and 12.
fn grouped(fake: &Fake) {
    fake.state().groups = vec![nook_app_model::nook_protocol::protocol::ProjectGroup {
        id: "group-shop".parse().unwrap(),
        name: "shop".parse().unwrap(),
        projects: ["app", "web"].map(|it| it.parse().unwrap()).to_vec(),
    }];
}

fn shop() -> Scope {
    Scope::Group("group-shop".parse().unwrap())
}

fn project(name: &str) -> Scope {
    Scope::Project(name.parse().unwrap())
}

fn press(keys: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn shown(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Scope {
    shell.read_with(cx, |shell, _| shell.scope.clone())
}

fn is_choosing(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> bool {
    let keys = shell.read_with(cx, |shell, _| shell.places.keys.clone());
    let is_choosing = shell.read_with(cx, |shell, _| shell.is_choosing_place());
    assert_eq!(cx.update(|window, _| keys.is_focused(window)), is_choosing);
    is_choosing
}

#[gpui::test]
fn a_number_goes_to_its_place_from_the_board_and_from_the_search(cx: &mut TestAppContext) {
    let fake = Fake::new();
    grouped(&fake);
    let (shell, _files, cx) = window(&fake, cx);
    for with in ["cmd", "ctrl"] {
        for (digits, expected) in [
            (&["1"][..], shop()),
            (&["1", "2"], project("web")),
            (&["0"], Scope::All),
            (&["1", "1"], project("app")),
        ] {
            press("ctrl-f", cx);
            cx.simulate_input("o");
            for digit in digits {
                press(&format!("{with}-{digit}"), cx);
            }
            assert_eq!(shown(&shell, cx), expected, "{with} {digits:?}");
            assert!(shell.read_with(cx, |shell, cx| shell.searched(cx).is_none()));
            assert!(!is_choosing(&shell, cx));
            press("escape", cx);
        }
    }
    press("cmd-2", cx);
    assert_eq!(shown(&shell, cx), project("app"));
    assert_eq!(said(&shell, cx), "Nothing has the number 2.");
}

#[gpui::test]
fn another_key_in_between_begins_a_new_number(cx: &mut TestAppContext) {
    let fake = Fake::new();
    grouped(&fake);
    let (shell, _files, cx) = window(&fake, cx);
    press("cmd-1 j cmd-2", cx);
    assert_eq!(shown(&shell, cx), shop());
    press("escape cmd-1 cmd-2", cx);
    assert_eq!(shown(&shell, cx), project("web"));
}

#[gpui::test]
fn in_the_sidebar_the_keys_choose_a_place_and_never_decide(cx: &mut TestAppContext) {
    let fake = Fake::new();
    grouped(&fake);
    let (shell, _files, cx) = window(&fake, cx);
    assert_eq!(shown(&shell, cx), project("app"));
    press("ctrl-p", cx);
    assert!(is_choosing(&shell, cx));
    for (keys, expected) in [
        ("j", project("web")),
        ("down", Scope::All),
        ("k", project("web")),
        ("g", Scope::All),
        ("shift-g", project("web")),
        ("1", shop()),
        ("1", project("app")),
        ("cmd-1", shop()),
        ("ctrl-j", project("app")),
    ] {
        press(keys, cx);
        assert_eq!(shown(&shell, cx), expected, "{keys}");
        assert!(is_choosing(&shell, cx), "{keys}");
    }
    for letter in ["a", "r", "s", "shift-d", "tab", "space"] {
        press(letter, cx);
        assert!(shell.read_with(cx, |shell, _| shell.is_board_in_front()));
    }
    press("j enter", cx);
    assert_eq!(shown(&shell, cx), project("web"));
    assert!(!is_choosing(&shell, cx));

    for back in ["escape", "ctrl-p", "h", "left"] {
        press("ctrl-p g", cx);
        assert_eq!(shown(&shell, cx), Scope::All);
        press(back, cx);
        assert_eq!(shown(&shell, cx), project("web"), "{back}");
        assert!(!is_choosing(&shell, cx));
    }
    // From the search, and after a dialog.
    press("ctrl-f ctrl-p", cx);
    assert!(is_choosing(&shell, cx));
    press("? escape", cx);
    assert!(is_choosing(&shell, cx));
    // Also if nothing had the keys.
    cx.update(Window::blur);
    press("g", cx);
    assert_eq!(shown(&shell, cx), Scope::All);
    assert!(is_choosing(&shell, cx));
}

#[gpui::test]
fn a_folded_group_is_open_while_one_of_its_projects_is_shown(cx: &mut TestAppContext) {
    let fake = Fake::new();
    grouped(&fake);
    let (shell, _files, cx) = window(&fake, cx);
    let fold = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                shell.fold(&"group-shop".parse().unwrap(), window, cx);
            });
        });
    };
    let listed = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, cx| {
            shell.listed(Nook::read(cx).snapshot()).len()
        })
    };
    assert_eq!(listed(cx), 4);
    fold(cx);
    assert_eq!((listed(cx), shown(&shell, cx)), (2, shop()));
    press("cmd-1 cmd-2", cx);
    assert_eq!((listed(cx), shown(&shell, cx)), (4, project("web")));
    press("cmd-0", cx);
    assert_eq!(listed(cx), 2);
    fold(cx);
    assert_eq!((listed(cx), shown(&shell, cx)), (4, Scope::All));
}

#[gpui::test]
fn the_numbers_are_there_while_cmd_or_ctrl_is_held_alone(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let hold = |held: Modifiers, cx: &mut VisualTestContext| {
        cx.simulate_modifiers_change(held);
        let at_once = shell.read_with(cx, |shell, _| shell.has_numbers());
        cx.executor().advance_clock(HELD);
        cx.run_until_parked();
        assert!(!at_once);
        shell.read_with(cx, |shell, _| shell.has_numbers())
    };
    for held in [Modifiers::command(), Modifiers::control()] {
        assert!(hold(held, cx));
        cx.simulate_modifiers_change(Modifiers::none());
        assert!(!hold(Modifiers::none(), cx));
    }
    assert!(!hold(Modifiers::shift(), cx));
    assert!(!hold(Modifiers::command_shift(), cx));
    // Not over a dialog, and not after another app came to the front.
    press("cmd-n", cx);
    assert!(!hold(Modifiers::command(), cx));
    press("escape", cx);
    assert!(hold(Modifiers::command(), cx));
    cx.deactivate_window();
    assert!(!shell.read_with(cx, |shell, _| shell.has_numbers()));
}
