use std::time::Duration;

use nook_core::protocol::{Response, Snapshot};
use nook_core::stop::{Stop, StoppedBy};
use nook_core::task::{Task, TaskState};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEventKind};

use super::Entry;
use crate::app::{App, Bottom, Link, Update};
use crate::fixtures::*;
use crate::form::Purpose;
use crate::last::Last;
use crate::parts::control;
use crate::project_form::Change;
use crate::theme::Scheme;
use crate::ui::Does;

use TaskState::{Cleaned, Dropped, Failed, NeedsReview, Passed, Queued, Running};

fn tasks(states: &[(u64, TaskState)]) -> Vec<Task> {
    let make = |&(number, state)| task(number, state, "why", 60);
    states.iter().map(make).collect()
}

/// The projects `a`, `b`, and so on without a task, `count` of them, in these groups.
fn letters(count: usize, groups: &[(&str, &str, &[&str])]) -> App {
    let names: Vec<String> = ('a'..='z').take(count).map(String::from).collect();
    let projects: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), name.as_str(), Vec::new()))
        .collect();
    let mut app = projects_app(Scheme::Plain, &projects);
    tell_groups(&mut app, groups);
    app
}

/// Four projects, of which `a` and `b` are in the group `shop`.
fn shop_of_two() -> App {
    letters(4, &[("shop", "Shop", &["a", "b"])])
}

fn entry(project: &str) -> Entry {
    Entry::Project(name(project))
}

fn shown(app: &App) -> Entry {
    app.spaces.shown_entry()
}

fn wrong(said: &str) -> Bottom {
    Bottom::Wrong(said.to_owned())
}

/// The daemon tells that the project of the space `number` has only these tasks now.
fn has_now(app: &mut App, number: u64, states: &[(u64, TaskState)]) {
    let snapshot = Snapshot {
        seq: 9,
        tasks: tasks(states),
    };
    app.daemon(number, Update::Message(Response::Snapshot(snapshot)));
}

#[test]
fn a_group_stands_where_its_first_project_would_with_its_projects_under_it() {
    let groups: &[(&str, &str, &[&str])] =
        &[("shop", "Shop", &["b", "d"]), ("tools", "Tools", &["e"])];
    assert_eq!(
        listed_rows(&letters(5, groups)),
        ["1 a", "2 shop", " 21 b", " 22 d", "3 c", "4 tools", " 41 e"]
    );
}

#[test]
fn the_tenth_entry_and_the_tenth_project_of_a_group_have_no_number() {
    let all = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
    let rows = listed_rows(&letters(11, &[("shop", "Shop", &all)]));
    assert_eq!(rows[9..], [" 19 i", " - j", "2 k"]);

    let rows = listed_rows(&letters(11, &[("shop", "Shop", &["j", "k"])]));
    assert_eq!(rows[8..], ["9 i", "- shop", " - j", " - k"]);
}

#[test]
fn typing_two_digits_shows_the_group_at_once_and_then_the_project_in_it() {
    let mut app = shop_of_two();
    type_keys(&mut app, "\u{10}1");
    assert_eq!(shown(&app), group("shop"));
    type_keys(&mut app, "2");
    assert_eq!(shown(&app), entry("b"));
    // The number of a project is complete, so this one begins again.
    type_keys(&mut app, "3");
    assert_eq!(shown(&app), entry("d"));

    // The group has no third project, and nothing else is chosen for it.
    type_keys(&mut app, "13");
    assert_eq!(shown(&app), group("shop"));
    assert_eq!(app.bottom, wrong("Nothing has the number 13."));
    assert!(app.list_has_keys());
}

#[test]
fn a_digit_goes_on_with_a_number_only_for_a_while_and_not_after_another_key() {
    let after = |passed: Duration, keys: &str| {
        let mut app = shop_of_two();
        type_keys(&mut app, "\u{10}1");
        app.clock += passed;
        type_keys(&mut app, keys);
        shown(&app)
    };
    assert_eq!(after(Duration::from_millis(1999), "2"), entry("b"));
    assert_eq!(after(Duration::from_secs(2), "2"), entry("c"));
    assert_eq!(after(Duration::ZERO, "x2"), entry("c"));

    // The clock can be set back meanwhile.
    let mut app = shop_of_two();
    app.clock = now();
    type_keys(&mut app, "\u{10}1");
    app.clock -= Duration::from_secs(1);
    type_keys(&mut app, "2");
    assert_eq!(shown(&app), entry("c"));

    // A click can come between, here on the heading of the list.
    let mut app = shop_of_two();
    type_keys(&mut app, "\u{10}1");
    render(&mut app, 132, 40);
    click(&mut app, (3, 2));
    type_keys(&mut app, "2");
    assert_eq!(shown(&app), entry("c"));
}

#[test]
fn a_number_that_nothing_in_the_list_has_changes_nothing_also_with_the_digits_after_it() {
    let mut app = shop_of_two();
    for (keys, says) in [
        ("\u{10}52", "Nothing has the number 52."),
        ("x13", "Nothing has the number 13."),
        ("2", "Nothing has the number 132."),
    ] {
        type_keys(&mut app, keys);
        assert_eq!(app.bottom, wrong(says));
        let before = if keys == "\u{10}52" {
            entry("a")
        } else {
            group("shop")
        };
        assert_eq!(shown(&app), before, "{keys}");
    }
    app.clock += Duration::from_secs(2);
    type_keys(&mut app, "2");
    assert_eq!(shown(&app), entry("c"));
}

#[test]
fn a_folded_group_hides_its_projects_and_their_numbers_still_show_them() {
    let mut app = shop_of_two();
    type_keys(&mut app, "\u{10}1z");
    let folded = ["1 shop", "2 c", "3 d"];
    assert_eq!(listed_rows(&app), folded);

    type_keys(&mut app, "12");
    assert_eq!(shown(&app), entry("b"));
    let open = ["1 shop", " 11 a", " 12 b", "2 c", "3 d"];
    assert_eq!(listed_rows(&app), open);
    // Leaving it hides them again.
    type_keys(&mut app, "j");
    assert_eq!(shown(&app), entry("c"));
    assert_eq!(listed_rows(&app), folded);

    type_keys(&mut app, "1z");
    assert_eq!(listed_rows(&app), open);
}

#[test]
fn z_on_a_project_folds_its_group_and_chooses_it_and_says_so_without_a_group() {
    let mut app = shop_of_two();
    type_keys(&mut app, "\u{10}12z");
    assert_eq!(shown(&app), group("shop"));
    assert_eq!(listed_rows(&app), ["1 shop", "2 c", "3 d"]);

    type_keys(&mut app, "2z");
    assert_eq!(said(&app), "Only a group can be folded.");
    assert_eq!(shown(&app), entry("c"));
}

#[test]
fn a_click_on_the_mark_of_a_group_folds_it_and_does_not_open_its_board() {
    let mut app = shop_of_two();
    app.show(&name("c"));
    let click_mark = |app: &mut App| {
        render(app, 132, 40);
        let mark = app.hits.place(&Does::Fold("shop".parse().unwrap()));
        let mark = mark.unwrap();
        click(app, (mark.x + 1, mark.y));
    };

    click_mark(&mut app);
    assert_eq!((shown(&app), listed_rows(&app).len()), (entry("c"), 3));
    click_mark(&mut app);
    assert_eq!((shown(&app), listed_rows(&app).len()), (entry("c"), 5));

    // The projects are listed while the board of one is shown, so the group is shown.
    app.show(&name("b"));
    click_mark(&mut app);
    assert_eq!((shown(&app), listed_rows(&app).len()), (group("shop"), 3));
    click_mark(&mut app);
    assert_eq!((shown(&app), listed_rows(&app).len()), (group("shop"), 5));
}

#[test]
fn the_board_of_a_group_has_the_tasks_of_all_its_projects_and_keeps_apart_equal_numbers() {
    let mut app = all_in_shop(&[
        (
            "api",
            tasks(&[(3, NeedsReview), (4, Running), (5, Cleaned)]),
        ),
        ("web", tasks(&[(3, Failed), (4, Passed), (6, Queued)])),
    ]);
    let screen = screen(&mut app, (160, 40));
    for card in ["3 · api", "4 · api", "3 · web", "4 · web", "6 · web"] {
        assert!(screen.contains(card), "{card}: {screen}");
    }
    assert!(screen.contains("shop group of 2"), "{screen}");
    let sums = "2 need you  1/8 running  1 queued  1 closed";
    assert!(screen.contains(sums), "{screen}");
    // The row of the group has the sums too.
    assert!(screen.contains("?2  ▸1  ·1  ✓1"), "{screen}");

    assert_eq!(chosen_card(&app), "api 3");
    app.choose(card_in(&app, "web", 3));
    assert_eq!(chosen_card(&app), "web 3");
    assert_eq!(app.spaces.shown().project, name("web"));
}

#[test]
fn the_limit_of_a_group_is_only_said_if_that_of_each_project_is_known() {
    let mut app = all_in_shop(&[("api", tasks(&[(1, Running)])), ("web", Vec::new())]);
    let unknown = nook_core::subscription::Slots {
        max_parallel: None,
        used: 0,
    };
    let web = app.spaces.by_project(&name("web")).unwrap().number;
    app.daemon(web, Update::Message(Response::Slots(unknown)));
    let screen = screen(&mut app, (120, 34));
    assert!(screen.contains("  1 running"), "{screen}");
}

#[test]
fn what_is_done_to_a_card_goes_to_its_project_and_its_dialog_names_it() {
    let mut app = all_in_shop(&[
        ("api", tasks(&[(3, NeedsReview)])),
        ("web", tasks(&[(3, NeedsReview)])),
    ]);
    for project in ["web", "api"] {
        app.choose(card_in(&app, project, 3));
        type_keys(&mut app, "D");
        let dialog = screen(&mut app, (120, 34));
        let title = format!("Drop task 3 · {project}?");
        assert!(dialog.contains(&title), "{title}: {dialog}");
        app.asks.clear();
        press(&mut app, KeyCode::Enter);
        let asked = app.asks.pop().map(answers::asked);
        let Some((_, answers::Asked::Do(of, Purpose::Act(_, task), _))) = asked else {
            panic!("nothing was dropped");
        };
        assert_eq!((of, task), (name(project), id(3)));
        press(&mut app, KeyCode::Esc);
    }
}

#[test]
fn the_details_of_a_card_close_if_a_card_of_another_project_is_chosen() {
    let mut app = all_in_shop(&[
        ("api", tasks(&[(3, NeedsReview)])),
        ("web", tasks(&[(3, NeedsReview)])),
    ]);
    press(&mut app, KeyCode::Enter);
    assert!(app.details.is_some());
    // The same project does not close them.
    app.turn_to(card_in(&app, "api", 3).space);
    assert!(app.details.is_some());

    press(&mut app, KeyCode::Tab);
    assert_eq!(chosen_card(&app), "web 3");
    let wanted = app.wanted().unwrap();
    assert_eq!((wanted.project, wanted.task), (name("web"), id(3)));
    app.choose(card_in(&app, "api", 3));
    assert!(app.details.is_none());
}

#[test]
fn tab_goes_through_the_projects_of_the_group_before_it_leaves_it() {
    let projects = [
        ("api", "api", tasks(&[(1, NeedsReview)])),
        ("web", "web", tasks(&[(1, Failed)])),
        ("docs", "docs", tasks(&[(2, NeedsReview)])),
    ];
    let mut app = projects_app(Scheme::Plain, &projects);
    tell_groups(&mut app, &[("shop", "shop", &["api", "web"])]);
    app.show_entry(&group("shop"));
    press(&mut app, KeyCode::Tab);
    assert_eq!(chosen_card(&app), "web 1");
    press(&mut app, KeyCode::Tab);
    assert_eq!(chosen_card(&app), "api 1");
    assert_eq!(shown(&app), group("shop"));

    // Only the others count as elsewhere.
    assert_eq!(app.elsewhere().waiting, 1);
    for project in ["api", "web"] {
        let number = card_in(&app, project, 1).space;
        has_now(&mut app, number, &[(1, Passed)]);
    }
    press(&mut app, KeyCode::Tab);
    assert_eq!(shown(&app), entry("docs"));
}

#[test]
fn the_search_and_the_closed_tasks_are_those_of_all_projects_of_the_group() {
    let closed = |number, state, days: u64| task(number, state, "why", days * 86400);
    let mut app = all_in_shop(&[
        (
            "api",
            vec![
                closed(1, Cleaned, 3),
                closed(2, Dropped, 1),
                task(7, Running, "why", 1),
            ],
        ),
        (
            "web",
            vec![
                closed(1, Cleaned, 2),
                closed(4, Cleaned, 1),
                task(8, Queued, "why", 1),
            ],
        ),
    ]);
    type_keys(&mut app, "/number 8\n");
    assert_eq!(chosen_card(&app), "web 8");

    // The last one first, and those of the same time in the order of their projects.
    let all = app.spaces.closed().into_iter().map(|(card, _)| card);
    let expected = [("api", 2), ("web", 4), ("web", 1), ("api", 1)];
    let expected = expected.map(|(project, number)| card_in(&app, project, number));
    assert_eq!(all.collect::<Vec<_>>(), expected);

    // What is done to the chosen one goes to its project.
    type_keys(&mut app, "vj");
    assert_eq!(app.chosen_card(), Some(card_in(&app, "web", 4)));
    assert_eq!(app.spaces.shown().project, name("web"));
    let list = screen(&mut app, (120, 34));
    assert!(list.contains("4 · web"), "{list}");
    press(&mut app, KeyCode::Enter);
    let wanted = app.wanted().unwrap();
    assert_eq!((wanted.project, wanted.task), (name("web"), id(4)));
    type_keys(&mut app, "\u{1b}k");
    assert_eq!(app.spaces.shown().project, name("api"));
    // Back on the board, it is the project of its card again.
    type_keys(&mut app, "q");
    assert_eq!(app.spaces.shown().project, name("web"));
    assert_eq!(chosen_card(&app), "web 8");
}

#[test]
fn a_card_that_leaves_the_board_gives_its_place_to_the_next_one() {
    let mut app = all_in_shop(&[
        ("api", tasks(&[(5, NeedsReview), (4, NeedsReview)])),
        ("web", tasks(&[(3, NeedsReview), (2, NeedsReview)])),
    ]);
    app.choose(card_in(&app, "api", 4));
    put(&mut app, task(4, Dropped, "why", 1));
    assert_eq!(chosen_card(&app), "web 3");

    // Without any task, none is chosen, and a new one is.
    let (api, web) = (card_in(&app, "api", 5).space, card_in(&app, "web", 3).space);
    has_now(&mut app, api, &[]);
    has_now(&mut app, web, &[]);
    assert_eq!(chosen_card(&app), "none");
    assert_eq!(app.current(), None);
    has_now(&mut app, web, &[(6, Running)]);
    assert_eq!(chosen_card(&app), "web 6");
}

#[test]
fn a_new_task_is_chosen_unless_something_is_open_about_another_project() {
    let start = || {
        let mut app = all_in_shop(&[
            ("api", tasks(&[(1, NeedsReview)])),
            ("web", tasks(&[(1, Running)])),
        ]);
        let web = card_in(&app, "web", 1).space;
        app.spaces.by_number_mut(web).unwrap().follow = Some((id(9), false));
        (app, web)
    };
    let now = [(1, Running), (9, Queued)];
    let (mut app, web) = start();
    has_now(&mut app, web, &now);
    assert_eq!(chosen_card(&app), "web 9");

    let (mut app, web) = start();
    press(&mut app, KeyCode::Enter);
    has_now(&mut app, web, &now);
    assert_eq!(chosen_card(&app), "api 1");
    assert_eq!(app.details.as_ref().map(|open| open.task), Some(id(1)));
    type_keys(&mut app, "\u{1b}");
    assert_eq!(chosen_card(&app), "web 9", "once nothing is open");
}

#[test]
fn digits_on_the_board_choose_the_task_with_that_number_at_once() {
    let numbers = [(1, NeedsReview), (8, Running), (18, Passed), (30, Queued)];
    let mut app = app(Scheme::Plain, tasks(&numbers));
    type_keys(&mut app, "1");
    assert_eq!(chosen_card(&app), "app 1");
    type_keys(&mut app, "8");
    assert_eq!(chosen_card(&app), "app 18");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.details.as_ref().map(|open| open.task), Some(id(18)));
    type_keys(&mut app, "\u{1b}");

    // The first digit of a longer number changes nothing and says what is there.
    type_keys(&mut app, "3");
    assert_eq!(chosen_card(&app), "app 18");
    assert_eq!(said(&app), "No task 3 is here. Type on for 30.");
    type_keys(&mut app, "0");
    assert_eq!(chosen_card(&app), "app 30");
    assert_eq!(app.bottom, Bottom::Keys);
}

#[test]
fn each_digit_of_a_task_that_is_there_gives_time_for_the_next_one() {
    let mut app = app(Scheme::Plain, tasks(&[(1, NeedsReview), (300, Queued)]));
    for digit in ["3", "0", "0"] {
        type_keys(&mut app, digit);
        app.clock += Duration::from_millis(1500);
    }
    assert_eq!(chosen_card(&app), "app 300");
}

#[test]
fn a_number_that_no_task_has_chooses_nothing_also_with_the_digits_after_it() {
    let numbers = [(8, Running), (1, NeedsReview), (12, Dropped)];
    let mut app = app(Scheme::Plain, tasks(&numbers));
    type_keys(&mut app, "28");
    assert_eq!(chosen_card(&app), "app 1", "28 never ends on task 8");
    assert_eq!(app.bottom, wrong("There is no task 28 on this board."));
    // More digits do not hold up a new number.
    app.clock += Duration::from_secs(1);
    type_keys(&mut app, "8");
    assert_eq!(app.bottom, wrong("There is no task 288 on this board."));
    app.clock += Duration::from_secs(1);
    type_keys(&mut app, "8");
    assert_eq!(chosen_card(&app), "app 8");
    assert_eq!(app.bottom, Bottom::Keys);

    type_keys(&mut app, "x18");
    assert_eq!(chosen_card(&app), "app 1", "18 never ends on task 8");
    assert_eq!(app.bottom, wrong("There is no task 18 on this board."));
    type_keys(&mut app, "x12");
    assert_eq!(chosen_card(&app), "app 1");
    let closed = "Task 12 is closed. v lists the closed tasks.";
    assert_eq!(app.bottom, wrong(closed));
}

#[test]
fn a_number_of_two_projects_chooses_one_and_typing_it_again_the_other() {
    let mut app = all_in_shop(&[
        ("api", tasks(&[(3, NeedsReview), (4, Running)])),
        ("web", tasks(&[(3, NeedsReview)])),
    ]);
    type_keys(&mut app, "3");
    assert_eq!(chosen_card(&app), "web 3");
    assert_eq!(
        said(&app),
        "2 projects have a task 3. This is the one of web. /3 finds the others."
    );
    type_keys(&mut app, "x3");
    assert_eq!(chosen_card(&app), "api 3");
    type_keys(&mut app, "x4");
    assert_eq!((chosen_card(&app).as_str(), said(&app)), ("api 4", ""));
}

#[test]
fn ctrl_j_and_ctrl_k_go_to_the_next_and_the_previous_entry_and_the_keys_stay() {
    let arrow = |code| KeyEvent::new(code, KeyModifiers::CONTROL);
    for (next, back) in [
        (control('j'), control('k')),
        (arrow(KeyCode::Down), arrow(KeyCode::Up)),
    ] {
        for in_the_list in [false, true] {
            let mut app = letters(3, &[("shop", "Shop", &["b"])]);
            if in_the_list {
                type_keys(&mut app, "\u{10}");
            }
            let mut seen = Vec::new();
            for key in [next, next, next, next, back] {
                press(&mut app, key);
                seen.push(shown(&app));
                assert_eq!(app.list_has_keys(), in_the_list);
            }
            let expected = [
                group("shop"),
                entry("b"),
                entry("c"),
                entry("c"),
                entry("b"),
            ];
            assert_eq!(seen, expected);
        }
    }
    // Without ctrl, the arrows move between the cards. Another key with it does nothing.
    let mut app = letters(3, &[]);
    press(&mut app, KeyCode::Down);
    press(&mut app, control('x'));
    assert_eq!(shown(&app), entry("a"));
}

#[test]
fn going_to_a_project_from_the_board_opens_it_so_that_it_is_not_marked() {
    let mut app = letters(2, &[]);
    app.spaces.by_project_mut(&name("b")).unwrap().is_marked = true;
    type_keys(&mut app, "\u{10}");
    press(&mut app, control('j'));
    assert!(app.spaces.shown().is_marked, "the list only shows it");
    type_keys(&mut app, "\u{1b}");
    press(&mut app, control('j'));
    assert!(!app.spaces.shown().is_marked);
}

#[test]
fn opening_the_board_of_a_group_takes_the_marks_of_its_projects_away() {
    let mut app = shop_of_two();
    type_keys(&mut app, "\u{10}");
    for project in ["a", "b", "c"] {
        app.spaces.by_project_mut(&name(project)).unwrap().is_marked = true;
    }
    let marks = |app: &App| -> Vec<bool> {
        let spaces = app.spaces.iter();
        spaces.map(|space| space.is_marked).collect()
    };
    type_keys(&mut app, "1");
    assert_eq!(marks(&app), [true, true, true, false]);
    type_keys(&mut app, "\n");
    assert_eq!(marks(&app), [false, false, true, false]);

    // While its board is open, a task of any of its projects is seen at once.
    let is_open = ["a", "b", "c"].map(|project| app.is_open(&name(project)));
    assert_eq!(is_open, [true, true, false]);
}

#[test]
fn each_board_keeps_its_card_also_if_the_group_is_renamed() {
    let projects = [
        ("api", "api", tasks(&[(1, NeedsReview), (2, Running)])),
        ("web", "web", tasks(&[(3, Running)])),
    ];
    let mut app = projects_app(Scheme::Plain, &projects);
    tell_groups(&mut app, &[("shop", "shop", &["api", "web"])]);
    app.show_entry(&group("shop"));
    app.choose(card_in(&app, "web", 3));
    app.show(&name("api"));
    assert_eq!(chosen_card(&app), "api 1");

    app.show_entry(&group("shop"));
    assert_eq!(chosen_card(&app), "web 3");
    tell_groups(&mut app, &[("shop", "Store", &["api", "web"])]);
    assert_eq!(app.board_name(), "Store");
    assert_eq!(chosen_card(&app), "web 3");
    assert_eq!(app.bottom, Bottom::Keys, "nothing that was shown is gone");
}

#[test]
fn if_another_client_removes_the_shown_group_the_project_of_the_chosen_card_is_shown() {
    let mut app = all_in_shop(&[
        ("api", tasks(&[(1, NeedsReview)])),
        ("web", tasks(&[(1, Running)])),
    ]);
    app.choose(card_in(&app, "web", 1));
    press(&mut app, KeyCode::Enter);

    tell_groups(&mut app, &[]);

    assert_eq!(shown(&app), entry("web"));
    let gone = "The group “shop” is gone. This is the board of web.";
    assert_eq!(said(&app), gone);
    assert_eq!(app.details.as_ref().map(|open| open.task), Some(id(1)));
    assert_eq!(chosen_card(&app), "web 1");
}

#[test]
fn a_group_that_is_not_shown_goes_without_a_word_and_esc_does_not_go_back_to_it() {
    let mut app = shop_of_two();
    type_keys(&mut app, "\u{10}1\n\u{10}2");
    tell_groups(&mut app, &[]);
    assert_eq!(app.bottom, Bottom::Keys);
    type_keys(&mut app, "\u{1b}");
    assert_eq!(shown(&app), entry("c"));
    assert!(!app.list_has_keys());
}

#[test]
fn if_the_chosen_project_leaves_the_shown_group_the_board_stays_unless_something_is_open() {
    let start = || {
        let mut app = all_in_shop(&[
            ("api", tasks(&[(1, NeedsReview)])),
            ("web", tasks(&[(1, Running)])),
        ]);
        app.choose(card_in(&app, "web", 1));
        app
    };
    let mut app = start();
    tell_groups(&mut app, &[("shop", "shop", &["api"])]);
    assert_eq!(shown(&app), group("shop"));
    assert_eq!(chosen_card(&app), "api 1");

    // What the user reads or writes about the task stays, on the board of its project.
    for key in ["\n", "s", "n"] {
        let mut app = start();
        type_keys(&mut app, key);
        tell_groups(&mut app, &[("shop", "shop", &["api"])]);
        assert_eq!(shown(&app), entry("web"), "{key:?}");
        assert!(app.details.is_some() || app.form.is_some(), "{key:?}");
    }
}

#[test]
fn a_project_that_another_client_removes_or_adds_is_gone_or_there_at_once() {
    let mut app = letters(3, &[("shop", "Shop", &["a", "b"])]);
    tell_projects(&mut app, &["b", "c"], &[("shop", "Shop", &["b"])]);
    assert_eq!(said(&app), "a is not in nook anymore.");
    assert_eq!(listed_rows(&app), ["1 shop", " 11 b", "2 c"]);

    app.bottom = Bottom::Keys;
    let groups: &[(&str, &str, &[&str])] = &[("shop", "Shop", &["b", "d"])];
    tell_projects(&mut app, &["b", "c", "d"], groups);
    assert_eq!(listed_rows(&app), ["1 shop", " 11 b", " 12 d", "2 c"]);
    assert_eq!(app.bottom, Bottom::Keys);
    assert_eq!(app.to_follow.len(), 1);
    assert_eq!(app.to_follow[0].project, name("d"));

    // The first project of all is no reason to say that something is gone.
    let mut app = no_project(Scheme::Plain);
    tell_projects(&mut app, &["a"], &[]);
    assert_eq!(app.bottom, Bottom::Keys);
    assert_eq!(shown(&app), entry("a"));
}

#[test]
fn a_group_without_a_project_that_is_listed_is_left_out() {
    let mut app = letters(2, &[]);
    let groups: &[(&str, &str, &[&str])] =
        &[("shop", "Shop", &["x"]), ("tools", "Tools", &["b", "x"])];
    tell_groups(&mut app, groups);
    assert_eq!(listed_rows(&app), ["1 a", "2 tools", " 21 b"]);
    app.show_entry(&group("tools"));
    let screen = screen(&mut app, (120, 34));
    assert!(screen.contains("Tools group of 1"), "{screen}");
}

#[test]
fn it_begins_with_what_was_open_last_and_leaves_out_what_is_gone() {
    let last = |project: &str, of: Option<&str>, folded: &[&str]| Last {
        project: name(project),
        group: of.map(|id| id.parse().unwrap()),
        folded: folded.iter().map(|id| id.parse().unwrap()).collect(),
    };
    let groups: &[(&str, &str, &[&str])] =
        &[("shop", "Shop", &["a", "b"]), ("tools", "Tools", &["c"])];
    let begins = |here: Option<&str>, last: Option<&Last>| {
        let mut app = letters(4, groups);
        app.spaces.begin(here.map(name).as_ref(), last);
        (shown(&app), app.spaces.folded().len())
    };
    assert_eq!(begins(None, None), (entry("a"), 0));
    let shop = last("b", Some("shop"), &["tools", "gone"]);
    assert_eq!(begins(None, Some(&shop)), (group("shop"), 1));
    assert_eq!(begins(Some("d"), Some(&shop)), (entry("d"), 1));
    let gone = last("b", Some("gone"), &[]);
    assert_eq!(begins(None, Some(&gone)), (entry("b"), 0));
    assert_eq!(begins(None, Some(&last("d", None, &[]))), (entry("d"), 0));
}

#[test]
fn what_was_open_last_is_told_with_the_group_and_what_is_folded() {
    let mut app = letters(3, &[("shop", "Shop", &["b", "c"])]);
    app.newly_open();
    type_keys(&mut app, "\u{10}21");
    assert_eq!(app.newly_open(), None, "the board that was left counts");
    type_keys(&mut app, "k\n");
    let last = app.newly_open().unwrap();
    assert_eq!(last.project, name("b"));
    assert_eq!(last.group, Some("shop".parse().unwrap()));
    assert_eq!(last.folded, []);
    type_keys(&mut app, "\u{10}z");
    let last = app.newly_open().unwrap();
    assert_eq!(last.folded, ["shop".parse().unwrap()]);
    assert_eq!(app.newly_open(), None);
}

#[test]
fn the_project_of_the_chosen_card_is_told_with_the_group_and_not_at_each_step() {
    let mut app = all_in_shop(&[
        ("api", tasks(&[(1, NeedsReview)])),
        ("web", tasks(&[(7, Running)])),
        ("docs", tasks(&[(9, Running)])),
    ]);
    app.give_the_board_the_keys();
    app.choose(card_in(&app, "web", 7));
    assert_eq!(app.newly_open().unwrap().project, name("web"));
    assert!(app.open_at_the_end().is_none(), "nothing changed");

    for (project, task) in [("api", 1), ("web", 7), ("docs", 9)] {
        app.choose(card_in(&app, project, task));
        assert_eq!(app.newly_open(), None, "a step to {project}");
    }
    // While the list has the keys, the board that was left counts.
    type_keys(&mut app, "\u{10}j");
    let (before, last) = app.open_at_the_end().unwrap();
    assert_eq!(before.project, name("web"));
    assert_eq!(last.project, name("docs"));
    assert_eq!((&last.group, &last.folded), (&before.group, &before.folded));

    // A project that has left the group is not the one to go on with.
    type_keys(&mut app, "\u{10}");
    app.choose(card_in(&app, "api", 1));
    tell_groups(&mut app, &[("shop", "shop", &["api", "docs"])]);
    assert_eq!(app.newly_open().unwrap().project, name("api"));
}

#[test]
fn without_a_chosen_card_the_first_project_of_the_group_is_told() {
    let mut app = letters(3, &[("shop", "Shop", &["b", "c"])]);
    app.show(&name("c"));
    app.newly_open();
    app.show_entry(&group("shop"));
    assert_eq!(app.newly_open().unwrap().project, name("b"));
    assert!(app.open_at_the_end().is_none());
    app.show(&name("a"));
    app.newly_open();
    assert!(app.open_at_the_end().is_none(), "it is no group");
}

#[test]
fn the_project_that_was_told_stays_until_a_card_is_chosen_also_if_a_folded_group_is_gone() {
    let mut app = letters(3, &[("shop", "Shop", &["b", "c"])]);
    app.show_entry(&group("shop"));
    let folded = vec!["gone".parse().unwrap()];
    let saved = |project: &str, group: &str| {
        Some(Last {
            project: name(project),
            group: Some(group.parse().unwrap()),
            folded: folded.clone(),
        })
    };
    app.told_open = saved("c", "shop");
    let last = app.newly_open().expect("the folded groups are others");
    assert_eq!((last.project, last.folded), (name("c"), vec![]));

    // One that is not in the group, or that was told with another group, is not kept.
    app.told_open = saved("a", "shop");
    assert_eq!(app.newly_open().unwrap().project, name("b"));
    app.told_open = saved("c", "gone");
    assert_eq!(app.newly_open().unwrap().project, name("b"));
}

#[test]
fn the_group_and_its_projects_are_lit_together_and_another_board_lights_only_one_row() {
    let mut app = shop_of_two();
    let lit = |app: &mut App| -> Vec<u16> {
        let buffer = render(app, 132, 40);
        let is_lit = |y: &u16| buffer[(0, *y)].symbol() == "▌";
        (0..40).filter(is_lit).collect()
    };
    assert_eq!(lit(&mut app), [7, 8]);
    app.show_entry(&group("shop"));
    assert_eq!(lit(&mut app), (4..=11).collect::<Vec<_>>());
    app.show(&name("c"));
    assert_eq!(lit(&mut app), [13, 14]);
}

/// The row `y` of the screen in 132 columns.
fn row(app: &mut App, y: usize) -> String {
    let screen = screen(app, (132, 40));
    screen.lines().nth(y).unwrap().to_owned()
}

#[test]
fn a_folded_group_has_the_marks_of_its_projects_and_an_open_one_leaves_them_to_these() {
    let mut app = shop_of_two();
    app.show(&name("c"));
    let b = app.spaces.by_project(&name("b")).unwrap().number;
    has_now(&mut app, b, &[(1, Running)]);
    let stop = Stop {
        by: StoppedBy::User,
        reason: None,
        at: now(),
    };
    let stop = Response::ProjectStop { stop: Some(stop) };
    app.daemon(b, Update::Message(stop));
    app.daemon(b, Update::Lost("gone".to_owned()));
    app.spaces.by_project_mut(&name("b")).unwrap().is_marked = true;

    let of_group = row(&mut app, 4);
    assert!(of_group.starts_with("  1  Shop ▾  "), "{of_group}");
    assert!(row(&mut app, 10).starts_with("   ●12 b ! ■"));
    app.spaces.fold(&"shop".parse().unwrap(), true);
    assert!(row(&mut app, 4).starts_with(" ●1  Shop ▸ ! ■"));
}

#[test]
fn the_row_of_a_group_without_counts_says_why_there_are_none() {
    let mut app = shop_of_two();
    assert!(row(&mut app, 5).contains("no open tasks"));
    let b = app.spaces.by_project(&name("b")).unwrap().number;
    app.daemon(b, Update::Lost("gone".to_owned()));
    assert!(row(&mut app, 5).contains("connection lost"));
    // The counts of the others are worth more.
    let a = app.spaces.by_project(&name("a")).unwrap().number;
    has_now(&mut app, a, &[(1, Running)]);
    assert!(row(&mut app, 5).contains("▸1"));
    app.spaces.by_project_mut(&name("b")).unwrap().link = Link::Connecting;
    assert!(row(&mut app, 5).contains("▸1"));
}

#[test]
fn the_counts_of_a_project_in_a_group_do_not_touch_the_line_beside_the_list() {
    let mut app = shop_of_two();
    let a = app.spaces.by_project(&name("a")).unwrap().number;
    let kinds = [(100, NeedsReview), (200, Running), (300, Queued)];
    let all = kinds.map(|(from, state)| (from..from + 100).map(move |number| (number, state)));
    let all: Vec<_> = all.into_iter().flatten().collect();
    has_now(&mut app, a, &all);
    let counts: String = row(&mut app, 8).chars().take(22).collect();
    assert_eq!(counts, "▌      ?100 ▸100     │");
}

#[test]
fn the_card_beside_another_project_is_not_said_to_be_before_or_after_the_chosen_one() {
    let waiting = Task {
        after: vec![id(1)],
        ..task(2, Queued, "why", 60)
    };
    let mut app = all_in_shop(&[
        ("api", vec![task(1, Running, "why", 60), waiting.clone()]),
        ("web", vec![task(1, Running, "why", 60), waiting]),
    ]);
    app.choose(card_in(&app, "api", 1));
    let screen = screen(&mut app, (80, 24));
    let says_after = |project: &str| {
        let card = format!("2 · {project}");
        let row = screen.lines().find(|row| row.contains(&card)).unwrap();
        row.trim_end().ends_with("after")
    };
    assert!(says_after("api"), "{screen}");
    assert!(!says_after("web"), "{screen}");
}

#[test]
fn a_reason_is_left_out_of_a_list_if_a_title_beside_a_project_has_too_little_room() {
    let mut app = all_in_shop(&[
        ("api", vec![task(1, NeedsReview, "why", 60)]),
        ("web", vec![task(1, NeedsReview, "why", 60)]),
    ]);
    for (width, has_reason) in [(40, false), (60, true)] {
        let screen = screen(&mut app, (width, 24));
        let mut rows = screen.lines().filter(|row| row.contains("1 · "));
        let row = rows.next().unwrap();
        assert_eq!(row.contains("why"), has_reason, "{width}: {screen}");
    }
}

#[test]
fn the_first_row_says_how_many_projects_the_group_has_only_with_room_for_all_of_it() {
    let mut app = letters(2, &[("shop", "A group with a long name", &["a", "b"])]);
    app.show_entry(&group("shop"));
    let mut seen = Vec::new();
    for width in (24..=100).rev() {
        let screen = screen(&mut app, (width, 24));
        let head = screen.lines().next().unwrap();
        let has_all = head.contains("A group with a long name group of 2");
        assert_eq!(head.contains(" group of"), has_all, "{width}: {head}");
        seen.push(has_all);
    }
    assert!(seen.contains(&true) && seen.contains(&false));
}

#[test]
fn a_long_name_of_a_group_is_cut_before_its_mark_and_escapes_what_a_terminal_would_obey() {
    let long = "検索結果を新しい順に並べ替えるグループ";
    let mut app = letters(2, &[("shop", long, &["a"])]);
    type_keys(&mut app, "\u{10}");
    for size in [(132, 40), (80, 24)] {
        let screen = screen(&mut app, size);
        let row = screen.lines().nth(4).unwrap();
        assert!(row.contains("検索結果を新… ▾"), "{row}");
    }
    let mut app = letters(2, &[("shop", "a\u{202e}b", &["a"])]);
    let screen = screen(&mut app, (132, 40));
    assert!(
        !screen.replace('\n', "").chars().any(controls),
        "{screen:?}"
    );
}

#[test]
fn a_stopped_project_of_the_group_is_named_on_its_board_and_a_lost_one_matters_more() {
    let mut app = all_in_shop(&[
        ("api", tasks(&[(1, NeedsReview)])),
        ("web", tasks(&[(1, Running)])),
    ]);
    let web = card_in(&app, "web", 1).space;
    let stop = Stop {
        by: StoppedBy::User,
        reason: Some("the disk is full".to_owned()),
        at: now(),
    };
    let stop = Response::ProjectStop { stop: Some(stop) };
    app.daemon(web, Update::Message(stop));
    let notice = row(&mut app, 1);
    assert!(notice.contains("■ web: "), "{notice}");
    let keys = "Choose it in the list, and s starts it again.";
    assert!(notice.contains(keys), "{notice}");
    let api = card_in(&app, "api", 1).space;
    app.daemon(api, Update::Lost("gone".to_owned()));
    let notice = row(&mut app, 1);
    assert!(notice.contains("Connection lost"), "{notice}");

    // A group itself cannot be stopped.
    type_keys(&mut app, "\u{10}s");
    assert!(app.project_form.is_none());
    let one = "Choose one project of the group to stop or start it.";
    assert_eq!(said(&app), one);
    type_keys(&mut app, "12s");
    let open = app.project_form.as_ref().map(|form| form.change.clone());
    assert_eq!(open, Some(Change::Start(name("web"))));
}

#[test]
fn a_click_on_the_number_of_a_card_shows_that_of_its_project() {
    let with_issue = |number| Task {
        issue: Some(issue(number)),
        ..task(1, NeedsReview, "why", 60)
    };
    let mut app = all_in_shop(&[("api", vec![with_issue(52)]), ("web", vec![with_issue(55)])]);
    render(&mut app, 160, 40);
    let web = app
        .hits
        .place(&Does::Task(card_in(&app, "web", 1)))
        .unwrap();
    let numbers = app.hits.places.iter();
    let mut numbers = numbers.filter(|(_, does)| matches!(does, Does::Number(_)));
    let number = numbers.find(|(at, _)| web.contains(at.as_position()));
    let at = number.unwrap().0;

    click(&mut app, (at.x, at.y));

    assert_eq!(app.spaces.shown().project, name("web"));
    let dialog = screen(&mut app, (160, 40));
    assert!(dialog.contains("Crash when the config file"), "{dialog}");
    // It shows the number and chooses nothing.
    type_keys(&mut app, "\u{1b}");
    assert_eq!(chosen_card(&app), "api 1");
}

#[test]
fn the_wheel_and_the_arrows_move_over_the_cards_of_all_projects() {
    let mut app = all_in_shop(&[
        ("api", tasks(&[(1, NeedsReview)])),
        ("web", tasks(&[(1, NeedsReview), (2, Running)])),
    ]);
    render(&mut app, 132, 40);
    type_keys(&mut app, "j");
    assert_eq!(chosen_card(&app), "web 1");
    press(&mut app, KeyCode::Left);
    assert_eq!(chosen_card(&app), "web 2");
    press(&mut app, KeyCode::Right);
    assert_eq!(chosen_card(&app), "api 1");
    let area = app.hits.place(&Does::Task(card_in(&app, "api", 1)));
    let area = area.unwrap();
    mouse(
        &mut app,
        MouseEventKind::ScrollDown,
        (area.x + 1, area.y + 1),
    );
    assert_eq!(chosen_card(&app), "web 1");
}

#[test]
fn a_lit_group_that_does_not_fit_ends_above_the_row_that_says_how_many_more_there_are() {
    let mut app = letters(
        9,
        &[("shop", "Shop", &["a", "b", "c", "d", "e", "f", "g", "h"])],
    );
    app.show_entry(&group("shop"));
    let screen = screen(&mut app, (120, 20));
    let left = |line: &str| line.chars().take(21).collect::<String>();
    let list: Vec<String> = screen.lines().map(left).collect();
    let more = list.iter().position(|row| row.contains("more")).unwrap();
    // Two rows are free above it at this height.
    assert!(!list[more - 2].starts_with('▌'), "{screen}");
    assert!(list[more - 3].starts_with('▌'), "{screen}");
}

#[test]
fn what_was_read_of_a_task_is_never_shown_for_that_of_another_project() {
    let mut app = all_in_shop(&[
        ("api", tasks(&[(18, NeedsReview)])),
        ("web", tasks(&[(18, NeedsReview)])),
    ]);
    app.choose(card_in(&app, "api", 18));
    render(&mut app, 120, 34);
    app.settle_details();
    give_results(&mut app, like_the_design().1);
    assert!(app.glance().is_some());

    app.choose(card_in(&app, "web", 18));
    app.settle_details();
    assert!(app.glance().is_none());
    assert_eq!(app.wanted().unwrap().project, name("web"));

    // What comes late for the other one is not taken either.
    app.read(crate::reader::Read::Results {
        project: name("api"),
        task: id(18),
        revision: app.wanted().unwrap().revision,
        results: Ok(Box::new(like_the_design().1)),
    });
    assert!(app.glance().is_none());
}

#[test]
fn the_cards_do_not_jump_if_the_choice_goes_from_one_project_to_another_and_back() {
    let many: Vec<_> = (1..=30).map(|number| (number, NeedsReview)).collect();
    for (size, heading) in [((120, 34), "Needs you ↑"), ((80, 24), "↑ ")] {
        let mut app = all_in_shop(&[("api", tasks(&many)), ("web", tasks(&many))]);
        let above = |app: &mut App| {
            let screen = screen(app, size);
            let (_, after) = screen.split_once(heading).expect("it is scrolled");
            after.split(' ').next().unwrap().to_owned()
        };
        render(&mut app, size.0, size.1);
        app.choose(card_in(&app, "web", 30));
        let before = above(&mut app);
        type_keys(&mut app, "k");
        assert_eq!(chosen_card(&app), "api 1");
        assert_eq!(above(&mut app), before);
    }
}

#[test]
fn folding_another_group_keeps_the_board_of_the_project_that_is_shown() {
    let groups: &[(&str, &str, &[&str])] =
        &[("shop", "Shop", &["a", "b"]), ("tools", "Tools", &["c"])];
    let mut app = letters(4, groups);
    app.show(&name("c"));
    render(&mut app, 132, 40);
    let mark = app.hits.place(&Does::Fold("shop".parse().unwrap()));
    let mark = mark.unwrap();
    click(&mut app, (mark.x + 1, mark.y));
    assert_eq!(shown(&app), entry("c"));
    assert_eq!(listed_rows(&app), ["1 shop", "2 tools", " 21 c", "3 d"]);
}

#[test]
fn the_board_of_a_group_without_a_task_is_for_the_project_from_before() {
    let mut app = shop_of_two();
    app.show(&name("b"));
    app.show_entry(&group("shop"));
    assert_eq!(app.spaces.shown().project, name("b"));
    app.show(&name("c"));
    app.show_entry(&group("shop"));
    assert_eq!(app.spaces.shown().project, name("a"), "c is not in it");
}

#[test]
fn after_a_decision_the_next_card_that_needs_the_user_is_chosen_in_any_project() {
    let all = [
        ("api", tasks(&[(1, NeedsReview), (3, NeedsReview)])),
        ("web", tasks(&[(1, NeedsReview), (3, NeedsReview)])),
    ];
    for at in 0..4 {
        let mut app = all_in_shop(&all);
        let mut others = app.board().column(crate::app::Group::NeedsYou).to_vec();
        app.choose(others[at]);
        app.asks.clear();
        type_keys(&mut app, "D\n");
        let (form, asked) = answers::asked(app.asks.pop().unwrap());
        let done = answers::granted(&app, form, asked);
        app.answered(done);
        others.remove(at);
        assert_eq!(app.spaces.selected(), Some(others[at.min(2)]), "{at}");
    }
}

#[test]
fn a_message_on_the_board_of_a_group_names_the_project() {
    let mut app = shop_of_two();
    app.tell_about(&name("a"), Bottom::done("Done.".to_owned()));
    assert_eq!(said(&app), "Done.");
    app.show_entry(&group("shop"));
    app.tell_about(&name("a"), Bottom::done("Done.".to_owned()));
    assert_eq!(said(&app), "a: Done.");
}

#[test]
fn the_help_of_the_list_is_about_groups_if_one_is_shown() {
    let mut app = shop_of_two();
    type_keys(&mut app, "\u{10}?");
    assert_eq!(app.help, Some(crate::help::Topic::Projects));
    type_keys(&mut app, "\u{1b}1?");
    assert_eq!(app.help, Some(crate::help::Topic::Groups));
}

#[test]
fn the_row_of_the_projects_in_a_new_task_takes_one_from_the_issues() {
    let mut app = shop_board(Scheme::Plain, (80, 16));
    press_keys(&mut app, "n\u{14}");
    for _ in 0..8 {
        press(&mut app, KeyCode::Down);
    }
    let screen = screen(&mut app, (80, 16));
    let rows: Vec<_> = screen.lines().collect();
    let last = rows.iter().position(|row| row.contains("#47")).unwrap();
    // Two empty rows are between the issues and the buttons.
    assert!(rows[last + 3].contains("esc cancel"), "{screen}");
    assert!(screen.contains("↑ 3  ↓ 0 more"), "{screen}");
}

#[test]
fn a_long_name_of_a_project_takes_a_sixth_of_the_list_and_a_short_one_only_its_width() {
    let long = "a-project-with-a-very-long-name";
    let of_group = all_in_shop(&[(long, vec![]), ("api", vec![])]);
    let short = all_in_shop(&[("web", vec![]), ("api", vec![])]);
    for (width, of_long, of_short) in [(12, 2, 2), (60, 10, 3), (120, 20, 3), (240, 31, 3)] {
        let found = |app: &App| crate::view::project_width(&app.spaces, width);
        assert_eq!((found(&of_group), found(&short)), (of_long, of_short));
    }
}
