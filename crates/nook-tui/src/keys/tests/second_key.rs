//! Two keys one after the other, and what can happen while the first one waits.

use std::time::Duration;

use super::*;
use crate::console::Whom;
use crate::input::letter_hint;
use crate::machine::ProjectKey;
use crate::project_group::Entry;
use crate::select::Place;
use crate::text::sentence;

use ratatui::crossterm::event::MouseEventKind;

fn last_row(app: &mut App) -> String {
    let screen = screen(app, SIZE);
    screen.lines().last().unwrap().trim_end().to_owned()
}

fn waits(app: &App) -> bool {
    matches!(app.bottom, Bottom::Waits(_))
}

fn lead(app: &App) -> Option<&ProjectKey> {
    match &app.console.as_ref()?.whom {
        Whom::Lead(Entry::Project(project)) => Some(project),
        Whom::Lead(Entry::Group(_)) | Whom::Shell(_) => None,
    }
}

fn waiting() -> App {
    let mut app = board();
    set(&mut app, "approve = \"x a\"\nreject = \"x r\"");
    type_keys(&mut app, "x");
    assert!(waits(&app));
    app
}

/// `docs/terminal-ui/keys.md#two-keys-one-after-the-other`
#[test]
fn the_row_names_what_can_follow_and_both_ways_do_it() {
    let mut app = waiting();
    assert_eq!(last_row(&mut app), " x  a Approve   r Reject   esc Cancel");
    let purpose = |app: App| app.form.map(|form| form.purpose);
    for (key, action) in [('a', Action::Approve), ('r', Action::Reject)] {
        let expected = Some(Purpose::Act(action, id(2)));
        let mut by_key = app.clone();
        type_keys(&mut by_key, &key.to_string());
        assert_eq!(purpose(by_key), expected);
        let place = app.hits.place(&Does::Action(action.key())).unwrap();
        let mut by_click = app.clone();
        click(&mut by_click, (place.x, place.y));
        assert_eq!(purpose(by_click), expected);
    }
    let mut alone = board();
    set(&mut alone, "approve = \"x a\"");
    type_keys(&mut alone, "x");
    assert_eq!(last_row(&mut alone), " x  a Approve   esc Cancel");
    let approve = Does::Action(KeyAction::Approve);
    let place = alone.hits.place(&approve).unwrap();
    click(&mut alone, (place.x, place.y));
    let expected = Some(Purpose::Act(Action::Approve, id(2)));
    assert_eq!(purpose(alone), expected);
    press(&mut app, KeyCode::Esc);
    let row = screen(&mut app, LARGE);
    assert!(row.contains(" x a Approve "), "{row}");
    type_keys(&mut app, " ");
    let list = screen(&mut app, SIZE);
    assert!(list.contains(" x a       Approve"), "{list}");
    type_keys(&mut app, "x");
    assert!(app.menu.is_none() && waits(&app));
}

#[test]
fn it_waits_in_every_window() {
    for (window, action) in [
        (Window::Details, KeyAction::Asked),
        (Window::Closed, KeyAction::Open),
        (Window::Talk, KeyAction::Finish),
        (Window::Lead, KeyAction::Clear),
        (Window::Terminal, KeyAction::CloseTerminal),
        (Window::Projects, KeyAction::AddProject),
    ] {
        let mut app = in_window(window);
        let mut by_default = app.clone();
        press_default(&mut by_default, action);
        let verb = action.verb();
        set(
            &mut app,
            &format!("[keys.{}]\n{verb} = \"x y\"", window.name()),
        );
        type_keys(&mut app, "x");
        let shown = screen(&mut app, SIZE);
        let name = sentence(&verb.replace('_', " "));
        let row = format!(" x  y {name}   esc Cancel");
        assert!(shown.contains(&row), "{window:?}: {shown}");
        type_keys(&mut app, "y");
        assert_eq!(seen(&app), seen(&by_default), "{window:?}");
    }
}

/// `docs/terminal-ui/keys.md#two-keys-one-after-the-other`
#[test]
fn any_other_key_ends_it_and_does_nothing_else() {
    let keys = [
        KeyCode::Esc.into(),
        KeyCode::Char('D').into(),
        KeyCode::Char('1').into(),
        KeyCode::Down.into(),
        KeyCode::Enter.into(),
        KeyCode::Char('q').into(),
        control('a'),
        control('p'),
    ];
    for key in keys {
        let mut app = waiting();
        let mut before = app.clone();
        before.bottom = Bottom::Keys;
        press(&mut app, key);
        assert_eq!(app.bottom, Bottom::Keys, "{key:?}");
        assert_eq!(seen(&app), seen(&before), "{key:?}");
        type_keys(&mut app, "D");
        assert!(app.form.is_some(), "{key:?}");
    }
    let mut app = waiting();
    type_keys(&mut app, "ф");
    assert_eq!(app.bottom, Bottom::Wrong(letter_hint().to_owned()));
    let mut app = waiting();
    press(&mut app, control('c'));
    assert_eq!(app.bottom, Bottom::Leave(LeaveKey::CtrlC));
}

#[test]
fn it_waits_as_long_as_the_row_says_so() {
    let mut app = waiting();
    app.clock += Duration::from_hours(24);
    app.tell(Bottom::Message("Something else.".to_owned()));
    assert!(last_row(&mut app).starts_with(" x  a Approve"));
    let mut other = app.clone();
    type_keys(&mut app, "a");
    assert!(app.form.is_some());
    press(&mut other, KeyCode::Esc);
    assert_eq!(said(&other), "Something else.");
}

#[test]
fn a_change_of_the_file_counts_for_the_second_key() {
    let mut app = waiting();
    save(&mut app, "[keys.board]\napprove = \"x y\"\n");
    assert_eq!(last_row(&mut app), " x  y Approve   esc Cancel");
    for (key, opens) in [("a", false), ("y", true)] {
        let mut app = app.clone();
        type_keys(&mut app, key);
        assert_eq!(app.form.is_some(), opens, "{key}");
    }
    // Nothing begins with it anymore, and `a` approves alone. It still does nothing now.
    save(&mut app, "");
    save(&mut app, "# nothing\n");
    assert_eq!(last_row(&mut app), " x  esc Cancel");
    type_keys(&mut app, "a");
    assert!(app.form.is_none() && !waits(&app));
    type_keys(&mut app, "a");
    assert!(app.form.is_some());
}

/// The second key is never for something else than what was there with the first one.
#[test]
fn what_is_gone_or_another_one_meanwhile_gets_no_second_key() {
    let mut app = waiting();
    let other = card_in(&app, "app", 1);
    app.spaces.select(other);
    assert_eq!(last_row(&mut app), " x  esc Cancel");
    type_keys(&mut app, "a");
    assert!(app.form.is_none() && !waits(&app));

    let mut app = in_window(Window::Details);
    set(&mut app, "approve = \"x a\"");
    type_keys(&mut app, "x");
    app.details = None;
    assert_eq!(last_row(&mut app), " x  esc Cancel");
    type_keys(&mut app, "a");
    assert!(app.form.is_none() && !waits(&app));
    type_keys(&mut app, "xa");
    assert!(app.form.is_some());

    let mut app = waiting();
    app.help = Some(Topic::Keys);
    let shown = screen(&mut app, SIZE);
    assert!(!shown.contains(" x  a Approve"), "{shown}");
    press(&mut app, KeyCode::Tab);
    assert_ne!(app.help, Some(Topic::Keys));
    press(&mut app, KeyCode::Esc);
    type_keys(&mut app, "a");
    assert!(app.help.is_none() && app.form.is_none());
}

#[test]
fn a_click_elsewhere_and_pasted_text_end_it_and_do_nothing_else() {
    let mut app = waiting();
    render(&mut app, SIZE.0, SIZE.1);
    let chosen = app.spaces.selected();
    let tasks = app.hits.tasks();
    let (other, _) = tasks.iter().find(|(_, task)| *task == id(1)).unwrap();
    for at in [(other.x + 2, other.y + 1), (0, SIZE.1 - 1)] {
        let mut app = app.clone();
        click(&mut app, at);
        assert_eq!(app.bottom, Bottom::Keys, "{at:?}");
        assert_eq!(app.spaces.selected(), chosen, "{at:?}");
    }
    let mut pasted = app.clone();
    pasted.event(Event::Paste("a".to_owned()));
    assert_eq!((pasted.bottom, pasted.form.is_none()), (Bottom::Keys, true));
    // Moving the mouse and another size are no answer.
    mouse(&mut app, MouseEventKind::Moved, (3, 3));
    app.event(Event::Resize(80, 24));
    assert!(waits(&app));

    // The name is not true anymore since it was drawn.
    let place = app.hits.place(&Does::Action(KeyAction::Approve)).unwrap();
    set(&mut app, "");
    click(&mut app, (place.x, place.y));
    assert!(app.form.is_none() && !waits(&app));
}

/// Clicks into the terminal are for the agent or the lead otherwise.
#[test]
fn a_click_into_a_terminal_ends_it_and_the_next_one_types_there() {
    for (window, action) in [
        (Window::Talk, KeyAction::Finish),
        (Window::Lead, KeyAction::Clear),
        (Window::Terminal, KeyAction::CloseTerminal),
    ] {
        let mut app = in_window(window);
        let (name, verb) = (window.name(), action.verb());
        set(&mut app, &format!("[keys.{name}]\n{verb} = \"x y\""));
        render(&mut app, SIZE.0, SIZE.1);
        let area = app.hits.text(Place::Agent).unwrap();
        let at = (area.x + 1, area.y + 1);
        let types = |app: &App| app.types_to_the_agent() || app.types_in_the_console();
        let before = seen(&app);
        type_keys(&mut app, "x");
        mouse(&mut app, MouseEventKind::ScrollUp, at);
        assert!(waits(&app), "{window:?}");
        click(&mut app, at);
        assert!(!waits(&app) && !types(&app), "{window:?}");
        assert_eq!(seen(&app), before, "{window:?}");
        click(&mut app, at);
        assert!(types(&app), "{window:?}");
    }
}

/// Neither the wheel nor what happens by itself lets the second key do something alone.
#[test]
fn it_still_waits_if_something_else_comes_to_the_front() {
    // `e` alone opens a dialog in the list of projects, which the wheel gives the keys.
    for (lines, list_has_keys) in [
        ("reject = \"x e\"", false),
        ("[keys.projects]\nadd_project = \"x e\"", true),
    ] {
        let mut app = many_projects(Scheme::Plain, 5, 1);
        set(&mut app, lines);
        render(&mut app, 132, 40);
        if list_has_keys {
            press(&mut app, control('p'));
        }
        let shown = app.spaces.shown_entry();
        type_keys(&mut app, "x");
        mouse(&mut app, MouseEventKind::ScrollDown, (5, 10));
        assert!(app.list_has_keys() && app.spaces.shown_entry() != shown);
        type_keys(&mut app, "e");
        assert!(app.project_form.is_none() && !waits(&app), "{lines}");
        type_keys(&mut app, "e");
        assert!(app.project_form.is_some(), "{lines}");
    }

    // The key is neither for the new task nor for its agent.
    let mut app = waiting();
    app.open_followed(id(5));
    assert!(app.talk.is_some());
    type_keys(&mut app, "a");
    assert!(app.form.is_none() && !waits(&app));
    assert_eq!(app.to_session, []);

    // Over a lead, the new task is only named, once the second key has done what it says.
    let mut app = in_window(Window::Lead);
    set(&mut app, "[keys.lead]\nclear = \"x y\"");
    type_keys(&mut app, "x");
    app.open_followed(id(5));
    assert!(waits(&app));
    press(&mut app, KeyCode::Esc);
    assert!(said(&app).starts_with("The agent of task 5 waits for you."));
}

#[test]
fn a_key_that_is_held_answers_nothing() {
    // A terminal sends the same as for a key that is pressed again.
    for times in 1..4 {
        let mut app = waiting();
        type_keys(&mut app, &"x".repeat(times));
        assert!(waits(&app), "{times}");
        type_keys(&mut app, "a");
        assert!(app.form.is_some(), "{times}");
        let mut app = shop_board(Scheme::Plain, SIZE);
        type_keys(&mut app, &"i".repeat(times + 1));
        assert!(waits(&app), "{times}");
        type_keys(&mut app, "p");
        assert_eq!(lead(&app), Some(&crate::fixtures::name("app")), "{times}");
    }
    // Another beginning is another key.
    let mut app = board();
    set(&mut app, "approve = \"x a\"\nreject = \"y a\"");
    type_keys(&mut app, "xy");
    assert_eq!(app.bottom, Bottom::Keys);
    // It is a second key only if the file says so.
    let mut app = board();
    set(&mut app, "drop = \"x x\"");
    type_keys(&mut app, "xx");
    assert!(app.form.is_some());
}

#[test]
fn to_leave_can_be_two_keys_too_which_are_pressed_twice() {
    let mut app = board();
    set(&mut app, "leave = \"x q\"");
    type_keys(&mut app, "xq");
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("Press x q again to leave nook."), "{shown}");
    let mut other = app.clone();
    type_keys(&mut app, "x");
    assert!(!app.leave);
    let mut ended = app.clone();
    type_keys(&mut app, "q");
    assert!(app.leave);
    type_keys(&mut ended, "jxq");
    assert!(!ended.leave && ended.bottom == Bottom::Leave(LeaveKey::Q));
    type_keys(&mut other, "jxq");
    assert!(!other.leave);
}

#[test]
fn the_row_is_there_without_hints_and_keeps_esc_if_it_is_narrow() {
    let mut app = board();
    let lines = "[screen]\nhints = false\n[keys.board]\napprove = \"x a\"\nreject = \"x r\"\n";
    save(&mut app, lines);
    app.bottom = Bottom::Keys;
    type_keys(&mut app, "x");
    let row = last_row(&mut app);
    assert!(
        row.ends_with(" x  a Approve   r Reject   esc Cancel"),
        "{row}"
    );
    for (width, expected) in [
        (38, " x  a Approve   r Reject   esc Cancel"),
        (37, " x  a Approve   esc Cancel"),
        (27, " x  a Approve   esc Cancel"),
        (26, " x  r Reject   esc Cancel"),
        (25, " x  esc Cancel"),
    ] {
        let mut app = waiting();
        let shown = screen(&mut app, (width, 20));
        assert_eq!(
            shown.lines().last().unwrap().trim_end(),
            expected,
            "{width}"
        );
    }
}

/// Keys about the result say why nothing can be decided while an agent works.
#[test]
fn in_a_conversation_its_own_keys_come_before_those_of_the_result() {
    let begins = |lines: &str, key: &str| {
        let mut app = in_window(Window::Talk);
        set(&mut app, &format!("[keys.talk]\n{lines}"));
        type_keys(&mut app, key);
        app
    };
    let after = |app: &mut App| {
        let shown = screen(app, SIZE);
        let row = shown.lines().find(|row| row.contains("esc Cancel"));
        row.map(|row| row.contains("y Finish"))
    };
    let lines = "finish = \"x y\"\nfix = \"x\"";
    assert_eq!(after(&mut begins(lines, "x")), Some(true));
    let lines = "finish = \"x\"\nfix = \"x y\"";
    let mut finishes = begins(lines, "x");
    assert_eq!(after(&mut finishes), None);
    let mut refused = begins("fix = \"x y\"", "x");
    assert_eq!(after(&mut refused), Some(false));
    type_keys(&mut refused, "y");
    assert!(matches!(refused.bottom, Bottom::Wrong(_)));
}

/// `docs/terminal-ui/keys.md#who-to-talk-to-and-where-to-open-a-terminal`
#[test]
fn who_to_talk_to_can_have_a_key_of_its_own() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    set(
        &mut app,
        "talk = \"w\"\ntalk_to_task = \"w r\"\ntalk_to_project = \"L\"\nwaiting_issues = \"w o\"",
    );
    let mut direct = app.clone();
    type_keys(&mut direct, "L");
    assert_eq!(lead(&direct), Some(&crate::fixtures::name("app")));
    let before = seen(&app);
    type_keys(&mut app, "i");
    assert!(!waits(&app));
    assert_eq!(seen(&app), before);

    // Who has another key than one after `talk` can still be clicked.
    type_keys(&mut app, "w");
    let row = last_row(&mut app);
    let expected =
        " Talk to  r Task 18   Lead of app   g Lead of shop   o Waiting issues   esc Cancel";
    assert_eq!(row, expected);
    let mut clicked = app.clone();
    let place = app.hits.place(&Does::Action(KeyAction::TalkToProject));
    let place = place.unwrap();
    click(&mut clicked, (place.x, place.y));
    assert_eq!(lead(&clicked), Some(&crate::fixtures::name("app")));
    let mut wrong = app.clone();
    type_keys(&mut wrong, "p");
    assert!(wrong.console.is_none() && !waits(&wrong));
    app.asks.clear();
    type_keys(&mut app, "r");
    assert!(app.console.is_none() && !app.asks.is_empty() && !waits(&app));

    // Those who can be talked to and `esc` come before what else follows.
    let mut app = shop_board(Scheme::Plain, SIZE);
    set(&mut app, "waiting_issues = \"i w\"\nread_issues = \"i r\"");
    type_keys(&mut app, "i");
    let talks = " Talk to  t Task 18   p Lead of app   g Lead of shop";
    for (width, others) in [
        (101, "   w Waiting issues   r Read issues"),
        (100, "   w Waiting issues"),
        (85, "   w Waiting issues"),
        (84, "   r Read issues"),
        (81, ""),
        (66, ""),
    ] {
        let shown = screen(&mut app, (width, 24));
        let row = shown.lines().last().unwrap().trim_end();
        assert_eq!(row, format!("{talks}{others}   esc Cancel"), "{width}");
    }

    // Another beginning than `talk` names only who follows it.
    let mut app = shop_board(Scheme::Plain, SIZE);
    set(&mut app, "talk_to_project = \"x r\"");
    type_keys(&mut app, "x");
    assert_eq!(last_row(&mut app), " x  r Lead of app   esc Cancel");
}

#[test]
fn where_a_terminal_opens_can_have_a_key_of_its_own() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    set(
        &mut app,
        "terminal_of_project = \"L\"\nwaiting_issues = \"! o\"",
    );
    let mut direct = app.clone();
    type_keys(&mut direct, "L");
    assert!(direct.console.is_some());
    type_keys(&mut app, "!");
    let row = last_row(&mut app);
    let expected = " Open a terminal in  t Task 18   app   o Waiting issues   esc Cancel";
    assert_eq!(row, expected);
    // Nobody is talked to after this key.
    type_keys(&mut app, "g");
    assert!(app.console.is_none() && !waits(&app));
    let place = direct.hits.place(&Does::Action(KeyAction::TalkToProject));
    assert!(place.is_none());

    let mut app = shop_board(Scheme::Plain, SIZE);
    set(&mut app, "terminal_of_project = \"x r\"");
    type_keys(&mut app, "x");
    assert_eq!(last_row(&mut app), " x  r Terminal of app   esc Cancel");
}

#[test]
fn a_talk_without_a_key_asks_after_a_click_and_its_entries_are_in_the_list() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    set(&mut app, "talk = []");
    app.press(Press::Do(KeyAction::Talk));
    let row = last_row(&mut app);
    let expected = " Talk to  Task 18   Lead of app   Lead of shop   esc Cancel";
    assert_eq!(row, expected);
    let place = app.hits.place(&Does::Action(KeyAction::TalkToProject));
    let place = place.unwrap();
    let mut clicked = app.clone();
    click(&mut clicked, (place.x, place.y));
    assert_eq!(lead(&clicked), Some(&crate::fixtures::name("app")));
    // No key is one of them, also not one that does something alone.
    type_keys(&mut app, "t");
    assert_eq!(app.bottom, Bottom::Keys);

    let talks = |app: &App| {
        let mut all = chosen_from(app);
        all.retain(|(_, name)| name.starts_with("Talk to") || name == "Open a conversation");
        all
    };
    let entry = |key: &str, name: &str| (key.to_owned(), format!("Talk to {name}"));
    let anybody = |key: &str| (key.to_owned(), "Open a conversation".to_owned());
    let expected = [
        anybody(""),
        entry("", "task 18"),
        entry("", "the lead of app"),
        entry("", "the lead of shop"),
    ];
    assert_eq!(talks(&app), expected);
    set(&mut app, "");
    assert_eq!(talks(&app), [anybody("i")]);
    set(&mut app, "talk_to_project = \"L\"\ntalk_to_task = []");
    let expected = [
        anybody("i"),
        entry("", "task 18"),
        entry("L", "the lead of app"),
    ];
    assert_eq!(talks(&app), expected);
}

#[test]
fn a_key_for_nobody_says_why() {
    let lines = "talk_to_task = \"f1\"\ntalk_to_project = \"f2\"\ntalk_to_group = \"f3\"";
    let mut empty = grouped(Scheme::Plain);
    empty.show(&crate::fixtures::name("docs"));
    let group = all_in_shop(&[("app", vec![]), ("api", vec![])]);
    for (app, key, says) in [
        (&empty, 1, "There is no task here."),
        (&group, 2, "No project is chosen here."),
        (&empty, 3, "This project is in no group."),
    ] {
        let mut app = app.clone();
        set(&mut app, lines);
        press(&mut app, KeyCode::F(key));
        assert_eq!(app.bottom, Bottom::Wrong(says.to_owned()));
        assert!(app.console.is_none());
    }
}

#[test]
fn a_message_with_two_keys_goes_when_they_change() {
    let text = "The agent of task 5 waits for you. On the board, i t opens the conversation.";
    for (lines, stays) in [("talk = \"w\"", false), ("talk_to_project = \"w\"", true)] {
        let mut app = board();
        let said = Bottom::Message(text.to_owned());
        app.bottom = said.clone();
        save(&mut app, &format!("[keys.board]\n{lines}\n"));
        assert_eq!(app.bottom == said, stays, "{lines}");
    }
}

#[test]
fn a_pair_of_which_one_is_two_keys_is_named_in_full() {
    let near = |lines: &str| pair(&keys(lines), KeyAction::Down, KeyAction::Up);
    assert_eq!(near("down = \"x j\"\nup = \"x k\""), "x j, x k");
    assert_eq!(
        near("down = \"ctrl+x j\"\nup = \"ctrl+x k\""),
        "ctrl+x j, ctrl+x k"
    );
    assert_eq!(near("up = \"ctrl+x k\""), "j, ctrl+x k");
    assert_eq!(near("down = \"ctrl+x j\""), "ctrl+x j, k");
}
