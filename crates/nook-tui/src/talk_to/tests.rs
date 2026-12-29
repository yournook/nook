use std::collections::BTreeMap;

use nook_core::protocol::LeadKey;
use nook_core::task::TaskState;
use nook_core::ui_settings::{KeyAction, Look};
use ratatui::crossterm::event::{Event, KeyCode, MouseEventKind};

use super::share;
use crate::app::{App, Bottom};
use crate::fixtures::*;
use crate::input::LETTER_HINT;
use crate::parts::control;
use crate::theme::Scheme;
use crate::ui::Does;

const SIZE: (u16, u16) = (120, 34);

/// The last row of the screen.
fn last_row(app: &mut App, size: (u16, u16)) -> String {
    let screen = screen(app, size);
    screen.lines().last().unwrap().trim_end().to_owned()
}

fn asks(app: &App) -> bool {
    matches!(app.bottom, Bottom::Waits(_))
}

fn lead(app: &App) -> Option<&LeadKey> {
    app.lead.as_ref().map(|lead| &lead.of)
}

#[test]
fn the_shorter_of_two_names_leaves_its_room_to_the_other() {
    for (first, second, room, expected) in [
        (3, 4, 20, (3, 4)),
        (30, 4, 20, (16, 4)),
        (4, 30, 20, (4, 16)),
        (30, 30, 20, (10, 10)),
        (30, 0, 20, (20, 0)),
        (0, 30, 20, (0, 20)),
        (30, 30, 21, (10, 11)),
        (5, 5, 0, (0, 0)),
    ] {
        assert_eq!(share(first, second, room), expected, "{first} {second}");
    }
}

#[test]
fn the_last_row_names_who_each_key_talks_to_and_leaves_out_what_is_not_there() {
    let project = |name: &str| {
        let mut app = grouped(Scheme::Plain);
        app.show(&crate::fixtures::name(name));
        app
    };
    let mut in_app = project("app");
    in_app.choose(card_in(&in_app, "app", 18));
    let mut of_api = shop_board(Scheme::Plain, SIZE);
    of_api.choose(card_in(&of_api, "api", 3));
    let empty_group = all_in_shop(&[("app", vec![]), ("api", vec![])]);
    let check = |name: &str, mut app: App, expected: &str| {
        for size in [SIZE, (80, 24)] {
            render(&mut app, size.0, size.1);
            press(&mut app, KeyCode::Char('i'));
            assert_eq!(last_row(&mut app, size), expected, "{name} {size:?}");
            press(&mut app, KeyCode::Esc);
        }
    };
    check(
        "a project in a group",
        in_app,
        " talk to  t task 18   p lead of app   g lead of shop   esc cancel",
    );
    check(
        "a group, where p is the project of the card",
        of_api,
        " talk to  t task 3   p lead of api   g lead of shop   esc cancel",
    );
    check(
        "a project without a group",
        project("website"),
        " talk to  t task 1   p lead of website   esc cancel",
    );
    check(
        "an empty project",
        project("docs"),
        " talk to  p lead of docs   esc cancel",
    );
    check(
        "a group without a task",
        empty_group,
        " talk to  g lead of shop   esc cancel",
    );
}

#[test]
fn each_key_talks_to_the_one_that_the_row_names() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.choose(card_in(&app, "api", 2));
    type_keys(&mut app, "ip");
    assert_eq!(lead(&app), Some(&of_project("api")));

    let mut app = shop_board(Scheme::Plain, SIZE);
    type_keys(&mut app, "ig");
    assert_eq!(lead(&app), Some(&of_group("shop")));

    let mut app = shop_board(Scheme::Plain, SIZE);
    app.choose(card_in(&app, "api", 2));
    app.asks.clear();
    type_keys(&mut app, "it");
    let asked = app.asks.iter().map(|ask| format!("{:?}", ask.want));
    let asked: Vec<_> = asked.collect();
    assert!(
        asked.iter().any(|it| it.contains("StartConversation")),
        "{asked:?}"
    );
    assert!(app.lead.is_none());
}

#[test]
fn a_full_width_letter_is_the_same_key() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    type_keys(&mut app, "iｐ");
    assert_eq!(lead(&app), Some(&of_project("app")));
}

#[test]
fn a_key_that_names_nobody_only_takes_the_question_back() {
    let keys = [
        KeyCode::Esc.into(),
        // It would drop the task, or start a new one.
        KeyCode::Char('D').into(),
        KeyCode::Char('n').into(),
        KeyCode::Enter.into(),
        KeyCode::Down.into(),
        control('p'),
        control('g'),
    ];
    for key in keys {
        let mut app = shop_board(Scheme::Plain, SIZE);
        let before = screen(&mut app, SIZE);
        press(&mut app, KeyCode::Char('i'));
        assert!(asks(&app));
        press(&mut app, key);
        assert_eq!(app.bottom, Bottom::Keys, "{key:?}");
        assert_eq!(screen(&mut app, SIZE), before, "{key:?}");
        assert!(lead_asks(&mut app).is_empty());
    }

    let mut app = shop_board(Scheme::Plain, SIZE);
    type_keys(&mut app, "iш");
    assert_eq!(app.bottom, Bottom::Wrong(LETTER_HINT.to_owned()));

    // There is no group, and no task.
    for keys in ["ig", "it"] {
        let mut app = grouped(Scheme::Plain);
        app.show(&name("docs"));
        type_keys(&mut app, keys);
        assert_eq!((app.lead.is_none(), &app.bottom), (true, &Bottom::Keys));
    }
    // No project of the group is chosen.
    let mut app = all_in_shop(&[("app", vec![]), ("api", vec![])]);
    type_keys(&mut app, "ip");
    assert_eq!((app.lead.is_none(), &app.bottom), (true, &Bottom::Keys));
}

#[test]
fn a_click_on_a_name_is_its_key_and_any_other_click_takes_the_question_back() {
    let asked = || {
        let mut app = shop_board(Scheme::Plain, SIZE);
        press(&mut app, KeyCode::Char('i'));
        render(&mut app, SIZE.0, SIZE.1);
        app
    };
    let mut app = asked();
    let at = app.hits.button(KeyCode::Char('g')).unwrap();
    click(&mut app, (at.x, at.y));
    assert_eq!(lead(&app), Some(&of_group("shop")));

    let mut app = asked();
    let chosen = app.spaces.selected();
    let (other, _) = app.hits.tasks().into_iter().next().unwrap();
    let beside = (0, SIZE.1 - 1);
    for at in [(other.x + 2, other.y + 1), beside] {
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('i'));
        render(&mut app, SIZE.0, SIZE.1);
        click(&mut app, at);
        assert_eq!(app.bottom, Bottom::Keys, "{at:?}");
        assert_eq!(app.spaces.selected(), chosen, "{at:?}");
        assert!(app.details.is_none() && app.lead.is_none());
    }
}

#[test]
fn another_size_and_what_happens_meanwhile_leave_the_question_there() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    press(&mut app, KeyCode::Char('i'));
    app.event(Event::Resize(80, 24));
    mouse(&mut app, MouseEventKind::Moved, (3, 3));
    assert!(asks(&app));
    let row = last_row(&mut app, (80, 24));
    assert!(row.ends_with("esc cancel"), "{row}");

    // What is said waits, so that the next key is still the answer.
    app.tell(Bottom::Message("Something else.".to_owned()));
    assert!(asks(&app));
    // The keys stay with those that the row names, also if another card is chosen now.
    app.spaces.select(card_in(&app, "api", 2));
    press(&mut app, KeyCode::Char('p'));
    assert_eq!(lead(&app), Some(&of_project("app")));

    let mut app = shop_board(Scheme::Plain, SIZE);
    press(&mut app, KeyCode::Char('i'));
    app.tell(Bottom::Message("Something else.".to_owned()));
    press(&mut app, KeyCode::Esc);
    assert_eq!(said(&app), "Something else.");
}

#[test]
fn over_another_board_or_the_list_of_projects_nobody_answers_the_question() {
    let to_website = |app: &mut App| app.show(&name("website"));
    let to_the_list = App::give_the_list_the_keys;
    for goes_on in [to_website, to_the_list] {
        let mut app = shop_board(Scheme::Plain, SIZE);
        press(&mut app, KeyCode::Char('i'));
        last_row(&mut app, SIZE);
        let place = app.hits.place(&Does::Action(KeyAction::TalkToProject));
        let place = place.unwrap();
        goes_on(&mut app);
        // A click on a name that is not drawn again yet.
        let mut clicked = app.clone();
        click(&mut clicked, (place.x, place.y));
        assert!(clicked.lead.is_none() && !asks(&clicked));
        // The next key is still the answer to it, and not for what is there now.
        assert_eq!(last_row(&mut app, SIZE).trim(), "talk to  esc cancel");
        for key in ['t', 'p', 'g'] {
            let mut app = app.clone();
            press(&mut app, KeyCode::Char(key));
            assert!(app.lead.is_none() && app.talk.is_none(), "{key}");
            assert_eq!(app.bottom, Bottom::Keys, "{key}");
        }
    }
}

#[test]
fn who_is_gone_meanwhile_is_said_to_be_gone() {
    let mut app = grouped(Scheme::Plain);
    app.show(&name("website"));
    press(&mut app, KeyCode::Char('i'));
    let snapshot = nook_core::protocol::Snapshot {
        seq: 2,
        tasks: vec![],
    };
    let snapshot = nook_core::protocol::Response::Snapshot(snapshot);
    from_daemon_of(&mut app, "website", snapshot);
    assert!(asks(&app));
    press(&mut app, KeyCode::Char('t'));
    assert_eq!(said(&app), "Task 1 is gone.");

    let mut app = shop_board(Scheme::Plain, SIZE);
    app.show(&name("app"));
    press(&mut app, KeyCode::Char('i'));
    app.spaces.take_groups(&[]);
    press(&mut app, KeyCode::Char('g'));
    assert_eq!(said(&app), "The group shop is not in nook anymore.");
}

/// Tells the app what the daemon says about `project`.
fn from_daemon_of(app: &mut App, project: &str, response: nook_core::protocol::Response) {
    let number = app.spaces.by_project(&name(project)).unwrap().number;
    app.daemon(number, crate::app::Update::Message(response));
}

#[test]
fn long_names_are_cut_so_that_every_key_and_esc_stay_there() {
    let task = task(12345, TaskState::Running, "", 1);
    let long = "検索結果の並べ替えと\u{1b}絞り込みとその他のたくさんの仕事";
    let mut app = projects_app(Scheme::Plain, &[("app", long, vec![task])]);
    let group = "A group with a name that is much too long for a row";
    tell_groups(&mut app, &[("shop", group, &["app"])]);
    app.spaces.shown_mut().label = long.to_owned();
    app.show(&name("app"));
    for size in [(80, 24), SIZE] {
        render(&mut app, size.0, size.1);
        press(&mut app, KeyCode::Char('i'));
        let row = last_row(&mut app, size);
        for wanted in ["t task 12345", "p lead of 検", "g lead of A", "esc cancel"] {
            assert!(row.contains(wanted), "{wanted}: {row}");
        }
        for key in ['t', 'p', 'g'] {
            assert!(app.hits.button(KeyCode::Char(key)).is_some(), "{row}");
        }
        press(&mut app, KeyCode::Esc);
    }
}

#[test]
fn without_hints_the_question_is_in_the_last_row_too() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    let hidden = Look::Text("[screen]\nhints = false\n".to_owned());
    app.begin_with_settings(&hidden, Ok(BTreeMap::new()));
    assert!(!app.look().has_hints);
    press(&mut app, KeyCode::Char('i'));
    let row = last_row(&mut app, SIZE);
    assert!(row.contains("talk to  t task 18"), "{row}");
    assert!(row.ends_with("esc cancel"), "{row}");
}

#[test]
fn i_in_the_list_talks_to_the_lead_of_what_is_chosen_there() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.give_the_list_the_keys();
    press(&mut app, KeyCode::Char('i'));
    assert_eq!(lead(&app), Some(&of_group("shop")));

    let mut app = grouped(Scheme::Plain);
    app.give_the_list_the_keys();
    type_keys(&mut app, "ji");
    assert_eq!(lead(&app), Some(&of_project("api")));

    let mut app = no_project(Scheme::Plain);
    press(&mut app, KeyCode::Char('i'));
    assert!(app.lead.is_none());
    let expected = "Without a project, there is no lead. n adds a project.";
    assert_eq!(said(&app), expected);
}
