use nook_protocol::task::TaskState;

use crate::app::{App, Bottom};
use crate::console::Whom;
use crate::fixtures::*;
use crate::input::letter_hint;
use crate::machine::ProjectKey;
use crate::parts::control;
use crate::project_group::Entry;
use crate::theme::Scheme;
use crate::ui::Does;
use nook_client::ui_settings::{KeyAction, Look};

use ratatui::crossterm::event::{Event, KeyCode, MouseEventKind};

const SIZE: (u16, u16) = (120, 34);

fn last_row(app: &mut App, size: (u16, u16)) -> String {
    let screen = screen(app, size);
    screen.lines().last().unwrap().trim_end().to_owned()
}

fn asks(app: &App) -> bool {
    matches!(app.bottom, Bottom::Waits(_))
}

fn lead(app: &App) -> Option<&ProjectKey> {
    match &app.console.as_ref()?.whom {
        Whom::Lead(Entry::Project(project)) => Some(project),
        Whom::Lead(Entry::Group(_)) | Whom::Shell(_) => None,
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
        " Talk to  t Task 18   p Lead of app   g Lead of shop   esc Cancel",
    );
    check(
        "a group, where p is the project of the card",
        of_api,
        " Talk to  t Task 3   p Lead of api   g Lead of shop   esc Cancel",
    );
    check(
        "a project without a group",
        project("website"),
        " Talk to  t Task 1   p Lead of website   esc Cancel",
    );
    check(
        "an empty project",
        project("docs"),
        " Talk to  p Lead of docs   esc Cancel",
    );
    check(
        "a group without a task",
        empty_group,
        " Talk to  g Lead of shop   esc Cancel",
    );
}

#[test]
fn each_key_talks_to_the_one_that_the_row_names() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.choose(card_in(&app, "api", 2));
    type_keys(&mut app, "ip");
    assert_eq!(lead(&app), Some(&name("api")));

    let mut of_project = grouped(Scheme::Plain);
    for app in [&mut app, &mut of_project] {
        app.console = None;
        type_keys(app, "ig");
        assert_eq!(open_lead(app).whom, Whom::Lead(group("shop")));
    }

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
    assert!(app.console.is_none());
}

#[test]
fn a_full_width_letter_is_the_same_key() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    type_keys(&mut app, "iｐ");
    assert_eq!(lead(&app), Some(&name("app")));
}

#[test]
fn a_key_that_names_nobody_only_takes_the_question_back() {
    let keys = [
        KeyCode::Esc.into(),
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
    assert_eq!(app.bottom, Bottom::Wrong(letter_hint().to_owned()));

    let mut app = grouped(Scheme::Plain);
    app.show(&name("docs"));
    for keys in ["it", "ig"] {
        type_keys(&mut app, keys);
        assert_eq!((app.console.is_none(), &app.bottom), (true, &Bottom::Keys));
    }
    let mut app = all_in_shop(&[("app", vec![]), ("api", vec![])]);
    type_keys(&mut app, "ip");
    assert_eq!((app.console.is_none(), &app.bottom), (true, &Bottom::Keys));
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
    let at = app.hits.button(KeyCode::Char('p')).unwrap();
    click(&mut app, (at.x, at.y));
    assert_eq!(lead(&app), Some(&name("app")));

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
        assert!(app.details.is_none() && app.console.is_none());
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
    assert!(row.ends_with("esc Cancel"), "{row}");

    app.tell(Bottom::Message("Something else.".to_owned()));
    assert!(asks(&app));
    app.spaces.select(card_in(&app, "api", 2));
    press(&mut app, KeyCode::Char('p'));
    assert_eq!(lead(&app), Some(&name("app")));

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
        let mut clicked = app.clone();
        click(&mut clicked, (place.x, place.y));
        assert!(clicked.console.is_none() && !asks(&clicked));
        assert_eq!(last_row(&mut app, SIZE).trim(), "Talk to  esc Cancel");
        for key in ['t', 'p', 'g'] {
            let mut app = app.clone();
            press(&mut app, KeyCode::Char(key));
            assert!(app.console.is_none() && app.talk.is_none(), "{key}");
            assert_eq!(app.bottom, Bottom::Keys, "{key}");
        }
    }
}

#[test]
fn who_is_gone_meanwhile_is_said_to_be_gone() {
    let mut app = grouped(Scheme::Plain);
    app.show(&name("website"));
    press(&mut app, KeyCode::Char('i'));
    let snapshot = nook_protocol::protocol::Snapshot {
        seq: 2,
        tasks: vec![],
    };
    let snapshot = nook_protocol::protocol::Response::Snapshot(snapshot);
    from_daemon_of(&mut app, "website", snapshot);
    assert!(asks(&app));
    press(&mut app, KeyCode::Char('t'));
    assert_eq!(said(&app), "Task 1 is gone.");
}

fn from_daemon_of(app: &mut App, project: &str, response: nook_protocol::protocol::Response) {
    let number = app.spaces.by_project(&name(project)).unwrap().number;
    app.daemon(number, crate::app::Update::Message(response));
}

#[test]
fn long_names_are_cut_so_that_every_key_and_esc_stay_there() {
    let task = task(12345, TaskState::Running, "", 1);
    let long = "検索結果の並べ替えと\u{1b}絞り込みとその他のたくさんの仕事";
    let mut app = projects_app(Scheme::Plain, &[("app", long, vec![task])]);
    app.spaces.shown_mut().label = long.to_owned();
    app.show(&name("app"));
    for size in [(80, 24), SIZE] {
        render(&mut app, size.0, size.1);
        press(&mut app, KeyCode::Char('i'));
        let row = last_row(&mut app, size);
        for wanted in ["t Task 12345", "p Lead of 検", "esc Cancel"] {
            assert!(row.contains(wanted), "{wanted}: {row}");
        }
        for key in ['t', 'p'] {
            assert!(app.hits.button(KeyCode::Char(key)).is_some(), "{row}");
        }
        press(&mut app, KeyCode::Esc);
    }
}

#[test]
fn two_long_names_share_the_row() {
    let long = "A name that is much too long for any row of any screen";
    let row_of = |project: &str, group: &str| {
        let mut app = shop_board(Scheme::Plain, SIZE);
        tell_groups(&mut app, &[("shop", group, &["app", "api"])]);
        app.spaces.shown_mut().label = project.to_owned();
        press(&mut app, KeyCode::Char('i'));
        last_row(&mut app, (80, 24))
    };
    for (project, group, expected) in [
        (
            long,
            long,
            " Talk to  t Task 18   p Lead of A name th…   g Lead of A name tha…   esc Cancel",
        ),
        (
            "app",
            long,
            " Talk to  t Task 18   p Lead of app   g Lead of A name that is mu…   esc Cancel",
        ),
        (
            long,
            "shop",
            " Talk to  t Task 18   p Lead of A name that is m…   g Lead of shop   esc Cancel",
        ),
    ] {
        assert_eq!(row_of(project, group), expected);
    }
}

#[test]
fn without_hints_the_question_is_in_the_last_row_too() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    let hidden = Look::Text("[screen]\nhints = false\n".to_owned());
    app.begin_with_settings(&hidden);
    assert!(!app.look().has_hints);
    press(&mut app, KeyCode::Char('i'));
    let row = last_row(&mut app, SIZE);
    assert!(row.contains("Talk to  t Task 18"), "{row}");
    assert!(row.ends_with("esc Cancel"), "{row}");
}

#[test]
fn i_in_the_list_talks_to_the_lead_of_what_is_chosen_there() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.give_the_list_the_keys();
    press(&mut app, KeyCode::Char('i'));
    assert_eq!(open_lead(&app).whom, Whom::Lead(group("shop")));

    let mut app = grouped(Scheme::Plain);
    app.give_the_list_the_keys();
    type_keys(&mut app, "ji");
    assert_eq!(lead(&app), Some(&name("api")));

    let mut app = no_project(Scheme::Plain);
    press(&mut app, KeyCode::Char('i'));
    assert!(app.console.is_none());
    let expected = "Without a project, there is no lead. n adds a project.";
    assert_eq!(said(&app), expected);
}
