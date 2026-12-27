//! The keys that go to the projects from the board and from their list: `ctrl+p`, and `ctrl`
//! with a number.

use nook_core::task::TaskState;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::*;
use crate::app::{App, Bottom};
use crate::help::Topic;
use crate::project_group::Entry;
use crate::session::Command;
use crate::terminal::Keyboard;

use TaskState::{NeedsReview, Passed, Queued, Running};

const WIDE: (u16, u16) = (132, 40);

const WITH_NUMBER: &str = "ctrl+1-9";

/// What names `ctrl` with a number, in a terminal that reports it.
pub(crate) fn project_key_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let after = |keys| {
        let mut app = grouped(scheme);
        app.keyboard = Keyboard::Exact;
        render(&mut app, size.0, size.1);
        press_keys(&mut app, keys);
        app
    };
    vec![
        ("project-keys-board", after(" ")),
        ("project-keys-list", after("\u{10} ")),
        ("project-keys-help", after("?j")),
    ]
}

#[test]
fn the_keys_and_the_help_name_ctrl_with_a_number_where_the_terminal_reports_it() {
    crate::golden::golden_screens(&crate::golden::TWO, project_key_screens);
}

#[test]
fn ctrl_with_a_number_is_named_nowhere_if_the_terminal_does_not_report_it() {
    for (keyboard, is_named) in [(Keyboard::Exact, true), (Keyboard::Plain, false)] {
        for size in [WIDE, (80, 24)] {
            for keys in ["", " ", "\u{10} "] {
                let mut app = grouped(Scheme::Plain);
                app.keyboard = keyboard;
                render(&mut app, size.0, size.1);
                type_keys(&mut app, keys);
                let shown = screen(&mut app, size);
                let is_named = is_named && !keys.is_empty();
                assert_eq!(shown.contains(WITH_NUMBER), is_named, "{keys:?}: {shown}");
            }
            let on_a_page = Topic::ALL.into_iter().filter(|&topic| {
                let mut app = grouped(Scheme::Plain);
                app.keyboard = keyboard;
                app.help = Some(topic);
                screen(&mut app, size).contains(WITH_NUMBER)
            });
            let expected: &[Topic] = if is_named { &[Topic::Projects] } else { &[] };
            assert_eq!(on_a_page.collect::<Vec<_>>(), expected);
        }
    }
}

/// `1 shop` with `11 api` and `12 web`, and `2 docs`. The board of `api` is shown, in a
/// terminal that reports `ctrl` with a digit.
fn shop_and_docs() -> App {
    let tasks = |states: &[(u64, TaskState)]| -> Vec<Task> {
        let make = |&(number, state)| task(number, state, "why", 60);
        states.iter().map(make).collect()
    };
    let api = tasks(&[
        (1, NeedsReview),
        (2, Running),
        (3, Queued),
        (4, NeedsReview),
        (12, Passed),
    ]);
    let all = [
        ("api", "api", api),
        ("web", "web", tasks(&[(5, Running)])),
        ("docs", "docs", tasks(&[(1, Passed), (2, Running)])),
    ];
    let mut app = projects_app(Scheme::Plain, &all);
    app.keyboard = Keyboard::Exact;
    tell_groups(&mut app, &[("shop", "shop", &["api", "web"])]);
    render(&mut app, WIDE.0, WIDE.1);
    let rows = ["1 shop", " 11 api", " 12 web", "2 docs"];
    assert_eq!(listed_rows(&app), rows);
    app
}

/// Presses each of `digits` with ctrl.
fn ctrl(app: &mut App, digits: &str) {
    for digit in digits.chars() {
        press(app, control(digit));
    }
}

fn shown(app: &App) -> Entry {
    app.spaces.shown_entry()
}

fn project(of: &str) -> Entry {
    Entry::Project(name(of))
}

fn wrong(said: &str) -> Bottom {
    Bottom::Wrong(said.to_owned())
}

#[test]
fn ctrl_with_one_digit_shows_a_group_or_a_project_and_with_two_a_project_of_the_group() {
    for in_the_list in [false, true] {
        let mut app = shop_and_docs();
        if in_the_list {
            type_keys(&mut app, "\u{10}");
        }
        for (digits, expected) in [
            ("2", project("docs")),
            ("1", group("shop")),
            // It goes on from the group, whose number was typed just now.
            ("2", project("web")),
            // The number of a project is complete, so this one begins again.
            ("2", project("docs")),
            ("11", project("api")),
        ] {
            ctrl(&mut app, digits);
            assert_eq!(shown(&app), expected, "{digits}, list: {in_the_list}");
            assert_eq!(app.bottom, Bottom::Keys);
            assert_eq!(app.list_has_keys(), in_the_list, "the keys stay");
        }
    }
}

#[test]
fn ctrl_with_a_second_digit_goes_on_only_for_2_seconds_and_not_after_another_key() {
    let after = |passed: Duration, between: Option<KeyEvent>| {
        let mut app = shop_and_docs();
        ctrl(&mut app, "1");
        app.clock += passed;
        if let Some(key) = between {
            press(&mut app, key);
        }
        ctrl(&mut app, "2");
        shown(&app)
    };
    assert_eq!(after(Duration::from_millis(1999), None), project("web"));
    assert_eq!(after(Duration::from_secs(2), None), project("docs"));
    for key in [control('x'), KeyCode::Char('x').into()] {
        assert_eq!(after(Duration::ZERO, Some(key)), project("docs"), "{key:?}");
    }
}

#[test]
fn a_number_with_ctrl_that_nothing_has_says_so_and_changes_nothing() {
    for in_the_list in [false, true] {
        let mut app = shop_and_docs();
        if in_the_list {
            type_keys(&mut app, "\u{10}");
        }
        ctrl(&mut app, "3");
        assert_eq!(app.bottom, wrong("Nothing has the number 3."));
        assert_eq!(shown(&app), project("api"));
        ctrl(&mut app, "1");
        assert_eq!(app.bottom, wrong("Nothing has the number 31."));
        assert_eq!(shown(&app), project("api"), "31 never ends on 1");

        press(&mut app, control('x'));
        ctrl(&mut app, "13");
        assert_eq!(app.bottom, wrong("Nothing has the number 13."));
        assert_eq!(shown(&app), group("shop"));

        press(&mut app, control('x'));
        ctrl(&mut app, "0");
        assert_eq!(app.bottom, wrong("Nothing has the number 0."));
        assert_eq!(app.list_has_keys(), in_the_list);
    }
}

#[test]
fn a_zero_and_then_a_digit_is_no_number_with_ctrl_and_without() {
    for with_ctrl in [false, true] {
        let mut app = shop_and_docs();
        type_keys(&mut app, "\u{10}");
        if with_ctrl {
            ctrl(&mut app, "02");
        } else {
            type_keys(&mut app, "02");
        }
        assert_eq!(app.bottom, wrong("Nothing has the number 02."));
        assert_eq!(shown(&app), project("api"));
    }
}

#[test]
fn a_terminal_that_does_not_report_ctrl_with_a_digit_goes_nowhere_with_it() {
    for in_the_list in [false, true] {
        let mut app = shop_and_docs();
        app.keyboard = Keyboard::Plain;
        type_keys(&mut app, "/why\n");
        assert!(app.search.is_some());
        if in_the_list {
            type_keys(&mut app, "\u{10}");
        }
        for digit in "0123456789".chars() {
            press(&mut app, control(digit));
            assert_eq!((shown(&app), &app.bottom), (project("api"), &Bottom::Keys));
            assert_eq!(app.list_has_keys(), in_the_list);
            assert!(app.search.is_some(), "the search goes on");
        }
    }
}

/// The board of `docs` is shown, and both projects of `shop` have a mark in the list.
fn shop_is_marked() -> App {
    let mut app = shop_and_docs();
    app.show_entry(&project("docs"));
    for project in ["api", "web"] {
        app.spaces.by_project_mut(&name(project)).unwrap().is_marked = true;
    }
    app
}

fn marks(app: &App) -> Vec<bool> {
    app.spaces.iter().map(|space| space.is_marked).collect()
}

#[test]
fn on_the_way_to_a_project_the_other_ones_of_its_group_keep_their_marks() {
    let mut app = shop_is_marked();
    ctrl(&mut app, "1");
    assert_eq!(shown(&app), group("shop"));
    assert_eq!(marks(&app), [true, true, false]);
    assert!(
        !app.is_open(&name("api")),
        "a new task that needs you marks it"
    );
    ctrl(&mut app, "2");
    assert_eq!(shown(&app), project("web"));
    assert_eq!(marks(&app), [true, false, false]);
    assert!(app.is_open(&name("web")));
}

#[test]
fn a_group_that_stays_on_the_board_loses_its_marks_once_its_number_cannot_go_on() {
    // Without a key, after the 2 seconds.
    let mut app = shop_is_marked();
    ctrl(&mut app, "1");
    let start = app.clock;
    app.set_clock(start + Duration::from_millis(1999));
    assert_eq!(marks(&app), [true, true, false]);
    app.set_clock(start + Duration::from_secs(2));
    assert_eq!(marks(&app), [false, false, false]);
    assert!(app.is_open(&name("api")));
    // Its own number again does not leave it.
    ctrl(&mut app, "1");
    assert!(app.is_open(&name("api")));

    // With another key, also one that does nothing or goes to the list.
    for key in [
        KeyCode::Char('x').into(),
        KeyCode::Char('2').into(),
        control('x'),
        control('p'),
    ] {
        let mut app = shop_is_marked();
        ctrl(&mut app, "1");
        press(&mut app, key);
        assert_eq!(marks(&app), [false, false, false], "{key:?}");
    }

    // With a click, here on the heading of the list.
    let mut app = shop_is_marked();
    ctrl(&mut app, "1");
    click(&mut app, (3, 2));
    assert_eq!(marks(&app), [false, false, false]);

    // With a digit that comes too late and begins another number.
    let mut app = shop_is_marked();
    ctrl(&mut app, "1");
    app.clock += Duration::from_secs(2);
    ctrl(&mut app, "2");
    assert_eq!(shown(&app), project("docs"));
    assert_eq!(marks(&app), [false, false, false]);

    // A further digit that nothing has does not end it before.
    let mut app = shop_is_marked();
    ctrl(&mut app, "13");
    assert_eq!(marks(&app), [true, true, false]);
    app.set_clock(app.clock + Duration::from_secs(2));
    assert_eq!(marks(&app), [false, false, false]);
}

#[test]
fn a_number_in_the_list_does_not_close_the_board_that_the_list_was_opened_from() {
    let mut app = shop_is_marked();
    app.show_entry(&group("shop"));
    type_keys(&mut app, "\u{10}j");
    assert_eq!(shown(&app), project("api"));
    ctrl(&mut app, "1");
    assert_eq!((shown(&app), app.list_has_keys()), (group("shop"), true));
    assert!(app.is_open(&name("api")));
}

/// Tells the app that `project` has another task now, the running task 6.
fn add_task_6(app: &mut App, project: &str) {
    let space = app.spaces.by_project(&name(project)).unwrap();
    let mut tasks: Vec<Task> = space.live.tasks().cloned().collect();
    tasks.push(task(6, Running, "why", 60));
    let (number, snapshot) = (space.number, Snapshot { seq: 2, tasks });
    app.daemon(number, Update::Message(Response::Snapshot(snapshot)));
}

#[test]
fn a_new_task_is_chosen_in_its_project_wherever_the_user_is_when_it_comes() {
    // On the board of its group, on that of another group, or on that of another project.
    for elsewhere in [None, Some(group("text")), Some(project("web"))] {
        let mut app = shop_and_docs();
        type_keys(&mut app, "2");
        let both: [(&str, &str, &[&str]); 2] = [
            ("shop", "shop", &["api", "web"]),
            ("text", "text", &["docs"]),
        ];
        tell_groups(&mut app, &both);
        app.show_entry(&group("shop"));
        app.spaces.by_project_mut(&name("api")).unwrap().follow = Some((id(6), false));
        if let Some(elsewhere) = &elsewhere {
            app.show_entry(elsewhere);
        }
        add_task_6(&mut app, "api");
        if elsewhere.is_none() {
            assert_eq!(chosen_card(&app), "api 6");
            app.choose(card_in(&app, "api", 3));
            assert_eq!(chosen_card(&app), "api 3", "only on the board of the group");
        }
        app.show_entry(&project("api"));
        assert_eq!(chosen_card(&app), "api 6", "{elsewhere:?}");
    }
}

#[test]
fn if_the_shown_project_is_removed_the_next_one_has_its_own_card() {
    let mut app = shop_and_docs();
    app.show_entry(&project("docs"));
    type_keys(&mut app, "1");
    tell_groups(&mut app, &[("shop", "shop", &["web", "docs"])]);
    app.show_entry(&group("shop"));
    app.choose(card_in(&app, "docs", 2));
    app.choose(card_in(&app, "web", 5));
    tell_groups(&mut app, &[]);
    assert_eq!(shown(&app), project("web"));
    tell_projects(&mut app, &["api", "docs"], &[]);
    assert_eq!(shown(&app), project("docs"));
    assert_eq!(chosen_card(&app), "docs 1");
}

#[test]
fn a_digit_alone_right_after_one_with_ctrl_begins_the_number_of_a_task() {
    let mut app = shop_and_docs();
    ctrl(&mut app, "1");
    type_keys(&mut app, "1");
    assert_eq!(shown(&app), group("shop"), "11 is a project");
    assert_eq!(chosen_card(&app), "api 1");
    type_keys(&mut app, "2");
    assert_eq!(chosen_card(&app), "api 12", "the task goes on");

    // It ended the number of the project, which does not go on after it.
    let mut app = shop_and_docs();
    ctrl(&mut app, "1");
    type_keys(&mut app, "2");
    assert_eq!(
        (shown(&app), chosen_card(&app)),
        (group("shop"), "api 2".into())
    );
    ctrl(&mut app, "2");
    assert_eq!(shown(&app), project("docs"));

    // The same after a number that nothing has.
    let mut app = shop_and_docs();
    ctrl(&mut app, "3");
    type_keys(&mut app, "2");
    assert_eq!((chosen_card(&app).as_str(), said(&app)), ("api 2", ""));
}

#[test]
fn ctrl_with_a_digit_ends_the_number_of_a_task_that_was_begun() {
    let mut app = shop_and_docs();
    type_keys(&mut app, "1");
    assert_eq!(chosen_card(&app), "api 1");
    ctrl(&mut app, "2");
    assert_eq!(shown(&app), project("docs"), "12 is another project");
    type_keys(&mut app, "2");
    assert_eq!(chosen_card(&app), "docs 2", "12 is no task here");

    // The same after a number that no task has.
    let mut app = shop_and_docs();
    type_keys(&mut app, "9");
    ctrl(&mut app, "2");
    assert_eq!((shown(&app), said(&app)), (project("docs"), ""));
}

#[test]
fn in_the_list_too_a_number_goes_on_only_with_digits_that_are_typed_in_the_same_way() {
    let mut app = shop_and_docs();
    type_keys(&mut app, "\u{10}");
    ctrl(&mut app, "1");
    type_keys(&mut app, "2");
    assert_eq!(shown(&app), project("docs"));
    type_keys(&mut app, "1");
    ctrl(&mut app, "2");
    assert_eq!(shown(&app), project("docs"));
    type_keys(&mut app, "12");
    assert_eq!(shown(&app), project("web"));
    assert!(app.list_has_keys());
}

#[test]
fn only_ctrl_alone_goes_to_a_project() {
    for modifiers in [
        KeyModifiers::ALT,
        KeyModifiers::CONTROL | KeyModifiers::ALT,
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    ] {
        for in_the_list in [false, true] {
            let mut app = shop_and_docs();
            if in_the_list {
                type_keys(&mut app, "\u{10}");
            }
            for char in ['2', 'p'] {
                press(&mut app, KeyEvent::new(KeyCode::Char(char), modifiers));
            }
            assert_eq!(shown(&app), project("api"), "{modifiers:?}");
            assert_eq!(app.list_has_keys(), in_the_list, "{modifiers:?}");
        }
    }
}

#[test]
fn each_board_keeps_what_was_chosen_while_ctrl_goes_to_others() {
    let mut app = shop_and_docs();
    type_keys(&mut app, "2");
    assert_eq!(chosen_card(&app), "api 2");
    ctrl(&mut app, "2");
    type_keys(&mut app, "1");
    assert_eq!(chosen_card(&app), "docs 1");

    ctrl(&mut app, "11");
    assert_eq!(chosen_card(&app), "api 2");
    type_keys(&mut app, "\u{10}");
    assert_eq!(chosen_card(&app), "api 2");
    type_keys(&mut app, "j\u{10}");
    assert_eq!((shown(&app), app.list_has_keys()), (project("api"), false));
    assert_eq!(chosen_card(&app), "api 2");
    ctrl(&mut app, "2");
    assert_eq!(chosen_card(&app), "docs 1");
}

#[test]
fn a_card_that_is_chosen_on_the_board_of_a_group_is_not_chosen_in_its_project() {
    let mut app = shop_and_docs();
    type_keys(&mut app, "2");
    ctrl(&mut app, "1");
    type_keys(&mut app, "3");
    assert_eq!(chosen_card(&app), "api 3");
    // The same board again, which is not left with that.
    ctrl(&mut app, "1");
    assert_eq!(
        (shown(&app), chosen_card(&app)),
        (group("shop"), "api 3".to_owned())
    );
    // The digit ends the number, so that the next one is not for project 12.
    type_keys(&mut app, "3");
    ctrl(&mut app, "2");
    assert_eq!(shown(&app), project("docs"));
    ctrl(&mut app, "11");
    assert_eq!(chosen_card(&app), "api 2");
    type_keys(&mut app, "4");
    ctrl(&mut app, "1");
    assert_eq!(chosen_card(&app), "api 3", "the group keeps its own");
    ctrl(&mut app, "1");
    assert_eq!(
        (shown(&app), chosen_card(&app)),
        (project("api"), "api 4".to_owned())
    );
}

#[test]
fn if_the_chosen_task_ends_while_the_group_is_shown_the_one_at_its_place_is_chosen() {
    let mut app = shop_and_docs();
    // Tasks 1 and 4 need the user, and task 3 is queued.
    type_keys(&mut app, "1");
    ctrl(&mut app, "1");
    type_keys(&mut app, "3");
    put(&mut app, task(1, TaskState::Dropped, "why", 60));
    ctrl(&mut app, "11");
    assert_eq!(shown(&app), project("api"));
    assert_eq!(chosen_card(&app), "api 4");
}

#[test]
fn from_one_group_to_another_the_projects_of_the_first_keep_their_cards() {
    let mut app = shop_and_docs();
    type_keys(&mut app, "2");
    let both: [(&str, &str, &[&str]); 2] = [
        ("shop", "shop", &["api", "web"]),
        ("text", "text", &["docs"]),
    ];
    tell_groups(&mut app, &both);
    ctrl(&mut app, "1");
    type_keys(&mut app, "3");
    ctrl(&mut app, "2");
    assert_eq!(shown(&app), group("text"));
    // The list goes from there to `web`, and to `api`, without the board of the first group.
    ctrl(&mut app, "kk");
    assert_eq!(shown(&app), project("api"));
    assert_eq!(chosen_card(&app), "api 2");
}

#[test]
fn if_a_project_leaves_the_shown_group_an_open_task_stays_and_else_its_own_card_is_chosen() {
    for (is_open, expected) in [(true, "api 3"), (false, "api 2")] {
        let mut app = shop_and_docs();
        type_keys(&mut app, "2");
        ctrl(&mut app, "1");
        type_keys(&mut app, "3");
        if is_open {
            type_keys(&mut app, "\n");
            assert!(app.details.is_some());
        }
        tell_groups(&mut app, &[("shop", "shop", &["web"])]);
        assert_eq!(app.details.is_some(), is_open);
        if !is_open {
            assert_eq!(shown(&app), group("shop"));
            app.show_entry(&project("api"));
        }
        assert_eq!(shown(&app), project("api"));
        assert_eq!(chosen_card(&app), expected);
    }
}

#[test]
fn the_task_behind_a_dialog_stays_chosen_if_a_project_left_the_group_meanwhile() {
    // The project of that task leaves, or the one that the dialog is for.
    for stays in ["web", "api"] {
        let mut app = shop_and_docs();
        type_keys(&mut app, "2");
        ctrl(&mut app, "1");
        type_keys(&mut app, "3\n");
        app.open_form(crate::form::Purpose::New, "", "");
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Right);
        assert_eq!(app.spaces.shown().project, name("web"));
        tell_groups(&mut app, &[("shop", "shop", &[stays])]);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.details.as_ref().map(|open| open.task), Some(id(3)));
        assert_eq!(shown(&app), project("api"), "{stays}");
        assert_eq!(chosen_card(&app), "api 3", "{stays}");
    }
}

#[test]
fn if_the_shown_group_is_removed_only_the_project_of_the_chosen_card_has_that_card() {
    let mut app = shop_and_docs();
    type_keys(&mut app, "2");
    ctrl(&mut app, "1");
    type_keys(&mut app, "3");
    app.choose(card_in(&app, "web", 5));
    tell_groups(&mut app, &[]);
    assert_eq!(shown(&app), project("web"));
    app.show_entry(&project("api"));
    assert_eq!(chosen_card(&app), "api 2");

    // Its card is the chosen one, and stays so.
    tell_groups(&mut app, &[("shop", "shop", &["api", "web"])]);
    app.show_entry(&group("shop"));
    app.choose(card_in(&app, "api", 3));
    tell_groups(&mut app, &[]);
    assert_eq!(
        (shown(&app), chosen_card(&app)),
        (project("api"), "api 3".to_owned())
    );
    app.show_entry(&project("docs"));
    app.show_entry(&project("api"));
    assert_eq!(chosen_card(&app), "api 3");
}

#[test]
fn a_project_that_joins_the_shown_group_keeps_its_own_card() {
    let mut app = shop_and_docs();
    ctrl(&mut app, "2");
    type_keys(&mut app, "1");
    assert_eq!(chosen_card(&app), "docs 1");
    app.show_entry(&group("shop"));
    tell_groups(&mut app, &[("shop", "shop", &["api", "web", "docs"])]);
    app.choose(card_in(&app, "docs", 2));
    assert_eq!(
        (shown(&app), chosen_card(&app)),
        (group("shop"), "docs 2".to_owned())
    );
    app.show_entry(&project("docs"));
    assert_eq!(chosen_card(&app), "docs 1");
}

#[test]
fn from_the_board_ctrl_with_a_number_opens_the_project_so_that_it_is_not_marked() {
    for in_the_list in [false, true] {
        let mut app = shop_and_docs();
        app.spaces.by_project_mut(&name("docs")).unwrap().is_marked = true;
        if in_the_list {
            type_keys(&mut app, "\u{10}");
        }
        ctrl(&mut app, "2");
        let is_marked = app.spaces.by_project(&name("docs")).unwrap().is_marked;
        assert_eq!(is_marked, in_the_list, "the list only shows it");
    }
}

#[test]
fn ctrl_p_gives_the_keys_to_the_list_and_back_and_w_does_nothing_anymore() {
    for size in [WIDE, (80, 24)] {
        let mut app = shop_and_docs();
        let board = screen(&mut app, size);
        type_keys(&mut app, "w");
        assert_eq!(screen(&mut app, size), board);
        assert!(!app.list_has_keys());

        press(&mut app, control('p'));
        assert!(app.list_has_keys());
        let list = screen(&mut app, size);
        assert!(list.contains("Projects"), "{list}");
        type_keys(&mut app, "w");
        assert_eq!(screen(&mut app, size), list);
        assert!(app.list_has_keys());

        press(&mut app, control('p'));
        assert!(!app.list_has_keys());
        assert_eq!(screen(&mut app, size), board);
    }
}

#[test]
fn ctrl_p_and_then_a_number_goes_to_a_project_with_ctrl_and_without() {
    for with_ctrl in [false, true] {
        let mut app = shop_and_docs();
        press(&mut app, control('p'));
        if with_ctrl {
            ctrl(&mut app, "12");
        } else {
            type_keys(&mut app, "12");
        }
        assert_eq!((shown(&app), app.list_has_keys()), (project("web"), true));
        press(&mut app, KeyCode::Enter);
        assert_eq!((shown(&app), app.list_has_keys()), (project("web"), false));
    }
}

#[test]
fn p_alone_still_opens_a_pull_request_and_the_other_p_shows_it() {
    let mut app = shop_and_docs();
    type_keys(&mut app, "12p");
    let asked = app.asks.pop().map(answers::asked);
    assert!(matches!(asked, Some((_, Asked::PullRequest(..)))));
    assert!(!app.list_has_keys());

    let mut app = grouped(Scheme::Plain);
    let mut passed = task(9, Passed, "why", 60);
    passed.pull_request = like_the_design_with_pull_requests()
        .into_iter()
        .find_map(|task| task.pull_request);
    put(&mut app, passed);
    app.spaces.shown_mut().select(id(9));
    type_keys(&mut app, "P");
    assert!(app.number.is_some() && !app.list_has_keys());
}

#[test]
fn in_the_list_of_keys_ctrl_p_and_ctrl_with_a_number_close_it_and_work() {
    let mut app = shop_and_docs();
    type_keys(&mut app, " ");
    ctrl(&mut app, "2");
    assert_eq!((shown(&app), app.menu), (project("docs"), None));
    type_keys(&mut app, " ");
    press(&mut app, control('p'));
    assert!(app.list_has_keys() && app.menu.is_none());
    type_keys(&mut app, " ");
    press(&mut app, control('p'));
    assert!(!app.list_has_keys() && app.menu.is_none());
}

/// Presses `ctrl+p` and `ctrl` with every digit, which changes nothing on the screen.
#[track_caller]
fn does_nothing(app: &mut App, what: &str) {
    let before = (screen(app, WIDE), shown(app), app.list_has_keys());
    for char in "p1234567890".chars() {
        press(app, control(char));
        let after = (screen(app, WIDE), shown(app), app.list_has_keys());
        assert_eq!(after, before, "{what}: ctrl+{char}");
    }
}

#[test]
fn where_text_is_typed_and_over_the_board_the_keys_of_the_projects_do_nothing() {
    for keys in [
        "\n", "v", "v\n", "?", "u", "n", "nFix it", "/", "/why", ":", ":new", "D", "o",
    ] {
        let mut app = shop_and_docs();
        type_keys(&mut app, keys);
        does_nothing(&mut app, keys);
    }
    // The dialogs about a project are opened in the list, which stays as it is behind them.
    for keys in ["\u{10}n", "\u{10}e", "\u{10}D"] {
        let mut app = shop_and_docs();
        type_keys(&mut app, keys);
        assert!(app.project_form.is_some());
        does_nothing(&mut app, keys);
    }
    let mut talk = talking_like_the_design(Scheme::Plain, WIDE);
    press(&mut talk, control('g'));
    does_nothing(&mut talk, "a conversation that is only read");
    does_nothing(
        &mut stuck_dialog(Scheme::Plain, WIDE, &[]),
        "the tasks behind one",
    );
    does_nothing(&mut choosing(Scheme::Plain, &[]), "a new project");
}

#[test]
fn while_the_user_types_to_the_agent_every_one_of_these_keys_is_for_the_agent() {
    let mut app = talking_like_the_design(Scheme::Plain, WIDE);
    app.to_session.clear();
    let before = shown(&app);
    for char in "p123456789".chars() {
        press(&mut app, control(char));
    }
    let typed = app.to_session.drain(..).map(|command| match command {
        Command::Type(bytes) => bytes,
        other => panic!("{other:?}"),
    });
    // As a terminal without exact keys sends them.
    let expected = b"\x101\x00\x1b\x1c\x1d\x1e\x1f\x7f9".map(|byte| vec![byte]);
    assert_eq!(typed.collect::<Vec<_>>(), expected);
    assert_eq!((shown(&app), app.list_has_keys()), (before, false));
    assert!(app.talk.is_some());
}

#[test]
fn without_a_project_ctrl_with_a_number_says_that_nothing_has_it() {
    let mut app = no_project(Scheme::Plain);
    app.keyboard = Keyboard::Exact;
    render(&mut app, WIDE.0, WIDE.1);
    ctrl(&mut app, "1");
    assert_eq!(app.bottom, wrong("Nothing has the number 1."));
    press(&mut app, control('p'));
    assert!(app.list_has_keys(), "there is no board to go to");
}

#[test]
fn ctrl_d_moves_the_card_on_the_board_and_not_behind_the_list() {
    let chosen_after = |keys: &str| {
        let mut app = shop_and_docs();
        render(&mut app, 80, 24);
        type_keys(&mut app, "g");
        let first = chosen_card(&app);
        type_keys(&mut app, keys);
        press(&mut app, control('d'));
        (first, chosen_card(&app))
    };
    let (first, chosen) = chosen_after("");
    assert_ne!(first, chosen);
    let (first, chosen) = chosen_after("\u{10}");
    assert_eq!(first, chosen);
}
