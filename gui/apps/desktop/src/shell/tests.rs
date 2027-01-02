use std::time::Duration;

use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowVisibility, point};
use nook_app_model::action::Do;
use nook_app_model::nook_protocol::base::BaseStatus;
use nook_app_model::nook_protocol::base::samples::{base, refusals};

use super::*;
use crate::fake::{Fake, key, key_in, no_answer, until, window};
use crate::nook::NookEvent;
use crate::screens::project::StopProject;
use crate::screens::talk::Talk;
use crate::screens::task::TaskWindow;
use crate::settings::tests::with_file;

const READ: Duration = COMES_AGAIN;

/// Opens the dialog for an approval, and sends it. The answer is held.
fn approve(fake: &Fake, cx: &mut VisualTestContext) {
    cx.update(|window, cx| decide::start(&key(1), Do::Approve, None, window, cx));
    fake.state().holds = Some("decide");
    until(cx, |cx| {
        cx.executor().advance_clock(READ);
        cx.simulate_keystrokes("cmd-enter");
        fake.count("decide 1") > 0
    });
}

/// The sentence at the bottom.
pub(crate) fn said(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
    shell.read_with(cx, |shell, _| {
        { shell.said.as_ref() }.map_or_else(String::new, |said| said.text.to_string())
    })
}

fn count(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> usize {
    cx.run_until_parked();
    shell.read_with(cx, |shell, _| shell.layers.len())
}

#[gpui::test]
fn a_late_answer_closes_the_dialog_that_asked_and_not_the_one_in_front(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    approve(&fake, cx);
    let asked = shell.read_with(cx, |shell, _| shell.layers[0].view.entity_id());
    cx.simulate_keystrokes("cmd-enter cmd-n");
    cx.simulate_input("a long text");
    assert_eq!(count(&shell, cx), 2);
    fake.state().holds = None;
    until(cx, |cx| said(&shell, cx).starts_with("Approved task 1"));
    assert_eq!(count(&shell, cx), 1);
    assert_ne!(
        shell.read_with(cx, |shell, _| shell.layers[0].view.entity_id()),
        asked
    );
    assert_eq!(fake.count("decide 1"), 1);

    // The keys are still in the field. Beside it, a click closes nothing that has a text.
    cx.simulate_input(" and more");
    cx.simulate_click(point(px(5.), px(5.)), Modifiers::default());
    assert_eq!(count(&shell, cx), 1);
    assert_eq!(said(&shell, cx), stays());
    cx.simulate_keystrokes("escape");
    assert_eq!(count(&shell, cx), 0);
}

#[gpui::test]
fn what_fails_is_said_also_if_its_dialog_is_closed(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    approve(&fake, cx);
    cx.simulate_keystrokes("escape");
    assert_eq!(count(&shell, cx), 0);
    fake.state().fails = true;
    fake.state().holds = None;
    until(cx, |cx| {
        let said = said(&shell, cx);
        said.starts_with("Not done: Approve task 1") && said.contains("disk is full")
    });
}

#[gpui::test]
fn a_click_beside_an_empty_dialog_closes_it(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    cx.simulate_keystrokes("cmd-n");
    assert_eq!(count(&shell, cx), 1);
    cx.simulate_click(point(px(5.), px(5.)), Modifiers::default());
    assert_eq!(count(&shell, cx), 0);
}

#[gpui::test]
fn no_time_is_looked_at_while_the_window_is_hidden(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let ticks = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = ticks.clone();
    cx.update(|_, cx| {
        let count = move |_, event: &NookEvent, _: &mut App| {
            if matches!(event, NookEvent::Ticked) {
                counted.set(counted.get() + 1);
            }
        };
        cx.subscribe(&Nook::of(cx), count).detach();
    });
    let in_a_while = |cx: &mut VisualTestContext| {
        ticks.set(0);
        for _ in 0..3 {
            cx.executor().advance_clock(TICK);
            cx.run_until_parked();
        }
        ticks.get()
    };
    assert_eq!(in_a_while(cx), 3);
    cx.simulate_visibility_change(WindowVisibility::Hidden);
    assert_eq!(in_a_while(cx), 0);
    cx.simulate_visibility_change(WindowVisibility::Visible);
    assert_eq!(in_a_while(cx), 3);
}

fn press(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn has_board_the_keys(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| shell.read(cx).focus.is_focused(window))
}

#[gpui::test]
fn a_new_task_takes_no_keys_from_the_dialog_in_front(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    press(cx, "cmd-n");
    cx.simulate_input("first");
    fake.state().holds = Some("run");
    press(cx, "cmd-enter");
    until(cx, |_| fake.count("run") > 0);
    press(cx, "cmd-n");
    cx.simulate_input("second");
    let chosen = shell.read_with(cx, |shell, _| shell.chosen.clone());
    fake.state().holds = None;
    until(cx, |cx| said(&shell, cx).starts_with("Created task 7"));
    assert_eq!(count(&shell, cx), 1);
    assert!(!has_board_the_keys(&shell, cx));
    // The letter goes into the text, and decides nothing.
    press(cx, "a");
    assert_eq!(count(&shell, cx), 1);
    assert_eq!(shell.read_with(cx, |shell, _| shell.chosen.clone()), chosen);
}

#[gpui::test]
fn a_late_question_takes_no_keys_from_the_dialog_in_front(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    fake.state().holds = Some("details");
    press(cx, "r");
    until(cx, |_| fake.count("details 2") > 0);
    press(cx, "cmd-n");
    let keys = |cx: &mut VisualTestContext| cx.update(|window, cx| window.focused(cx));
    let before = keys(cx);
    fake.state().holds = None;
    let asks = shell.read_with(cx, |shell, _| shell.layers[0].focus.clone());
    until(cx, |cx| {
        shell.read_with(cx, |shell, _| shell.layers[0].keys != asks)
    });
    assert_eq!(keys(cx), before);
    // Once the other one is closed, they go where the question wants them.
    press(cx, "escape");
    let wants = shell.read_with(cx, |shell, _| shell.layers[0].keys.clone());
    assert_eq!(keys(cx), Some(wants));
}

#[gpui::test]
fn keys_that_are_nowhere_go_to_what_is_in_front(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    cx.update(|window, cx| {
        window.blur(cx);
        window.refresh();
    });
    press(cx, "enter");
    assert!(shell.read_with(cx, |shell, _| shell.front::<TaskWindow>().is_some()));
}

fn find_text(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
    shell.read_with(cx, |shell, cx| shell.find.read(cx).text().to_owned())
}

fn finds(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| shell.read(cx).find.focus_handle(cx).is_focused(window))
}

/// In the project `App`, in which the titles are `first` and `second`.
fn with_titles<'a>(
    fake: &Fake,
    cx: &'a mut TestAppContext,
) -> (Entity<Shell>, tempfile::TempDir, &'a mut VisualTestContext) {
    fake.state().titles = ["first", "second"];
    window(fake, cx)
}

#[gpui::test]
fn the_keys_of_the_search_open_it_and_give_the_keys_back(cx: &mut TestAppContext) {
    let (shell, _files, cx) = with_titles(&Fake::new(), cx);
    for open in ["ctrl-f", "cmd-f", "/"] {
        press(cx, open);
        assert!(finds(&shell, cx), "{open}");
        // It is empty, so once is enough.
        press(cx, "escape");
        assert!(has_board_the_keys(&shell, cx), "{open}");
    }
    let chosen = |cx: &mut VisualTestContext| shell.read_with(cx, |shell, _| shell.chosen.clone());
    for go in ["enter", "down"] {
        assert_eq!(chosen(cx), Some(key(2)));
        press(cx, "ctrl-f");
        cx.simulate_input("FIR");
        assert_eq!(chosen(cx), Some(key(1)));
        press(cx, go);
        assert!(has_board_the_keys(&shell, cx), "{go}");
        let found = (chosen(cx), find_text(&shell, cx));
        assert_eq!(found, (Some(key(1)), "FIR".to_owned()));
        // First the words, and then the keys.
        press(cx, "ctrl-f escape");
        assert_eq!(find_text(&shell, cx), "");
        assert!(finds(&shell, cx));
        press(cx, "escape k");
    }
}

#[gpui::test]
fn ctrl_f_moves_in_a_text(cx: &mut TestAppContext) {
    let (shell, _files, cx) = with_titles(&Fake::new(), cx);
    press(cx, "ctrl-f");
    cx.simulate_input("ab");
    press(cx, "home ctrl-f");
    cx.simulate_input("x");
    assert_eq!(find_text(&shell, cx), "axb");
}

#[gpui::test]
fn what_is_found_stays_until_another_project_is_shown(cx: &mut TestAppContext) {
    let (shell, _files, cx) = with_titles(&Fake::new(), cx);
    press(cx, "ctrl-f");
    cx.simulate_input("first");
    press(cx, "down enter");
    until(cx, |cx| count(&shell, cx) == 1);
    press(cx, "escape");
    assert_eq!(
        (count(&shell, cx), find_text(&shell, cx).as_str()),
        (0, "first")
    );
    press(cx, "ctrl-j");
    assert_eq!(find_text(&shell, cx), "");
    let chosen = shell.read_with(cx, |shell, _| shell.chosen.clone());
    assert_eq!(chosen, Some(key_in("web", 2)));
}

#[gpui::test]
fn a_card_that_is_clicked_during_a_search_opens_and_has_the_keys(cx: &mut TestAppContext) {
    let (shell, _files, cx) = with_titles(&Fake::new(), cx);
    press(cx, "ctrl-f");
    cx.simulate_input("second");
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_card(key(2), window, cx));
    });
    press(cx, "escape");
    assert_eq!(count(&shell, cx), 0);
    assert!(has_board_the_keys(&shell, cx));
}

fn place(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Scope {
    shell.read_with(cx, |shell, _| shell.scope.clone())
}

fn let_go(key: &'static str, cx: &mut VisualTestContext) {
    let keystroke = Keystroke::parse(key).unwrap();
    cx.simulate_event(KeyUpEvent { keystroke });
}

#[gpui::test]
fn nook_is_left_only_if_its_key_is_pressed_twice(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let _home = with_file("[menu_bar]\nkeep = false\n", cx);
    press(cx, "q");
    assert_eq!(
        said(&shell, cx),
        "Press q again to leave nook. The tasks keep running."
    );
    press(cx, "j q");
    assert_eq!(cx.windows().len(), 1);
    // Later, nobody knows that it was asked.
    cx.executor().advance_clock(SAYS_FOR);
    press(cx, "q");
    assert_eq!(cx.windows().len(), 1);
    // Held, it comes again without the person.
    press(cx, "q q q");
    assert_eq!(cx.windows().len(), 1);
    let_go("q", cx);
    press(cx, "q");
    assert_eq!(cx.windows().len(), 0);
}

#[gpui::test]
fn two_keys_leave_nook_too(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let text = "[menu_bar]\nkeep = false\n[keys.board]\nleave = \"z z\"\n";
    let _home = with_file(text, cx);
    let press_both = |cx: &mut VisualTestContext| {
        for _ in 0..2 {
            press(cx, "z");
            let_go("z", cx);
        }
    };
    press_both(cx);
    assert!(said(&shell, cx).starts_with("Press z z again"));
    press(cx, "z");
    let_go("z", cx);
    press(cx, "z");
    assert_eq!(cx.windows().len(), 0);
}

#[gpui::test]
fn the_sidebar_is_hidden_until_it_has_the_keys(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let is_hidden = |cx: &mut VisualTestContext| shell.read_with(cx, |it, _| it.hides_sidebar);
    press(cx, "b");
    assert!(is_hidden(cx));
    press(cx, "ctrl-p");
    assert!(!is_hidden(cx));
    press(cx, "b");
    assert!(is_hidden(cx));
    assert!(has_board_the_keys(&shell, cx));
    press(cx, "b");
    assert!(!is_hidden(cx));
}

#[gpui::test]
fn what_is_found_comes_one_after_the_other_and_else_n_is_for_a_new_task(cx: &mut TestAppContext) {
    let fake = Fake::new();
    fake.state().more = 2;
    let (shell, _files, cx) = with_titles(&fake, cx);
    let chosen =
        |cx: &mut VisualTestContext| shell.read_with(cx, |shell, _| shell.chosen.clone().unwrap());
    let all = |cx: &mut VisualTestContext| cx.update(|_, cx| shell.read(cx).found(cx));
    press(cx, "/");
    cx.simulate_input("s");
    press(cx, "enter");
    let found = all(cx);
    assert!(found.len() > 1);
    assert_eq!(chosen(cx), found[0]);
    press(cx, "n");
    assert_eq!(chosen(cx), found[1]);
    press(cx, "N N");
    assert_eq!(chosen(cx), found[found.len() - 1]);
    assert_eq!(count(&shell, cx), 0);
    press(cx, "escape n");
    assert_eq!(count(&shell, cx), 1);
}

#[gpui::test]
fn the_lead_of_a_group_is_opened_from_a_board_in_it(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    press(cx, "i g");
    assert_eq!(said(&shell, cx), say!("This project is in no group."));
    press(cx, "i p");
    assert!(shell.read_with(cx, |shell, _| shell.front::<Talk>().is_some()));
}

#[gpui::test]
fn the_keys_in_the_sidebar_are_about_the_project_there(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    press(cx, "ctrl-p");
    press(cx, "s");
    assert!(shell.read_with(cx, |shell, _| shell.front::<StopProject>().is_some()));
    press(cx, "escape");
    // Asks for its directory.
    press(cx, "n");
    assert!(cx.did_prompt_for_paths());
    let before = place(&shell, cx);
    press(cx, "j");
    assert_ne!(place(&shell, cx), before);
}

#[gpui::test]
fn the_key_updates_the_base_branch_and_says_what_came_of_it(cx: &mut TestAppContext) {
    let fake = Fake::new();
    fake.state().base = Some(base(0, 3));
    let (shell, _files, cx) = window(&fake, cx);
    let knows = |cx: &mut VisualTestContext, base: &BaseStatus| {
        cx.run_until_parked();
        cx.update(|_, cx| {
            let snapshot = Nook::read(cx).snapshot();
            let project = snapshot.project(&"app".parse().unwrap());
            project.and_then(|it| it.base()) == Some(base)
        })
    };
    until(cx, |cx| knows(cx, &base(0, 3)));
    let unknown = BaseStatus {
        on_github: None,
        ..base(0, 0)
    };
    for (is, says, helps) in [
        (base(0, 3), "Updated main with 3 commits".to_owned(), false),
        (unknown, no_answer().to_string(), false),
        (base(2, 0), refusals().swap_remove(0).to_string(), true),
    ] {
        fake.change(|state| state.base = Some(is.clone()));
        until(cx, |cx| knows(cx, &is));
        press(cx, "B");
        until(cx, |cx| said(&shell, cx) == says);
        let offers = shell.read_with(cx, |shell, _| shell.said.as_ref().unwrap().offers.is_some());
        assert_eq!(offers, helps, "{says}");
    }
    assert_eq!(fake.count("update base"), 3);

    // The person can look at it there.
    let offer = shell.read_with(cx, |shell, _| {
        shell.said.as_ref().and_then(|said| said.offers.clone())
    });
    let offer = offer.expect("a terminal helps");
    assert_eq!(offer.name, "Open terminal");
    cx.update(|window, cx| (offer.does)(window, cx));
    until(cx, |_| {
        fake.count(r#"open terminal {"project":"app"}"#) == 1
    });
}
