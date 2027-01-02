use std::time::Duration;

use nook_protocol::lead::LeadOf;
use nook_protocol::protocol::{Request, Response};
use nook_protocol::terminal::TerminalSize;

use super::{AGAIN_AFTER, Asked, Phase, Whom};
use crate::app::{App, Bottom, Link};
use crate::clipboard::Clipboard;
use crate::fixtures::*;
use crate::input::{Top, letter_hint};
use crate::keys::Press;
use crate::parts::control;
use crate::select::Place;
use crate::session::{Command, Update, What};
use crate::theme::Scheme;
use crate::ui::Does;
use nook_client::ui_settings::{KeyAction, Look};

use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};

mod shell;

const SIZE: (u16, u16) = (120, 34);

fn shown(app: &mut App) -> String {
    screen(app, SIZE)
}

fn talking() -> App {
    let mut app = shop_board(Scheme::Plain, SIZE);
    talk_to_lead(&mut app, name("app"), SIZE, "ready");
    app
}

fn beside() -> App {
    let mut app = talking();
    press(&mut app, control('g'));
    app
}

/// Long enough that the next key is meant for the UI.
fn pauses(app: &mut App) {
    app.clock += Duration::from_secs(1);
}

fn typed(app: &mut App) -> Vec<u8> {
    let commands = app.to_session.drain(..);
    let typed = commands.filter_map(|command| match command {
        Command::Type(bytes) => Some(bytes),
        _ => None,
    });
    typed.flatten().collect()
}

fn phase(app: &App) -> &Phase {
    &open_lead(app).phase
}

fn ended() -> What {
    What::Message(Response::SessionEnded)
}

fn lost() -> What {
    What::Lost("the daemon stopped".to_owned())
}

fn resized(rows: u16, cols: u16) -> What {
    What::Message(Response::SessionResized(terminal(rows, cols)))
}

fn terminal(rows: u16, cols: u16) -> TerminalSize {
    TerminalSize {
        rows: rows.try_into().unwrap(),
        cols: cols.try_into().unwrap(),
    }
}

#[test]
fn to_look_at_the_board_and_the_list_starts_nothing_and_asks_nothing() {
    let mut app = grouped(Scheme::Plain);
    app.asks.clear();
    for keys in ["", "\u{10}", "jjj", "k"] {
        press_keys(&mut app, keys);
        shown(&mut app);
        app.clock += Duration::from_mins(1);
        app.settle_talk();
    }
    assert!(lead_asks(&mut app).is_empty());
    assert_eq!(app.to_session, []);
}

#[test]
fn to_open_a_conversation_starts_the_program_and_then_follows_its_terminal() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.asks.clear();
    app.open_lead(name("app"));

    let screen = shown(&mut app);
    assert!(screen.contains("◆  The lead of app"), "{screen}");
    assert!(screen.contains("The lead starts…"), "{screen}");
    assert_eq!(app.to_session, []);
    let asked: Vec<Request> = app.asks.iter().map(request).collect();
    let project = name("app");
    assert_eq!(
        asked,
        [Request::StartLead {
            of: LeadOf::Project(project.name.clone())
        }]
    );

    answer_lead(
        &mut app,
        Asked::Start,
        Ok(Response::LeadStarted {
            projects: Vec::new(),
        }),
    );
    shown(&mut app);
    let area = app.hits.text(Place::Agent).unwrap();
    let size = terminal(area.height, area.width);
    let number = open_lead(&app).number;
    let opens = Command::OpenConsole {
        number,
        whom: Whom::Lead(project.into()),
        size,
    };
    assert_eq!(app.to_session, [opens]);
    app.to_session.clear();
    app.settle_console();
    assert_eq!(app.to_session, [], "once is enough");

    assert_eq!(phase(&app), &Phase::Attaching);
    tell_lead(&mut app, resized(area.height, area.width));
    assert_eq!(phase(&app), &Phase::Typing);
    print_lead(&mut app, "hello");
    assert!(shown(&mut app).contains("hello"));
    assert!(app.bottom == Bottom::Keys, "nothing was lost");
}

fn request(ask: &crate::asker::Ask) -> Request {
    match &ask.want {
        crate::asker::Want::Daemon(_, request) => (**request).clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn with_a_daemon_of_another_version_no_conversation_opens() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.asks.clear();
    app.spaces.shown_mut().link = Link::OtherVersion;
    app.open_lead(name("app"));
    assert!(app.console.is_none() && app.asks.is_empty());
    assert!(said(&app).contains("another version"), "{}", said(&app));
}

#[test]
fn who_left_before_the_start_was_refused_is_told_why() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.asks.clear();
    app.open_lead(name("app"));
    press(&mut app, KeyCode::Esc);
    assert!(app.console.is_none());
    answer_lead(&mut app, Asked::Start, Err("the disk is full"));
    assert_eq!(
        said(&app),
        "The lead of app did not start: the disk is full"
    );

    app.open_lead(name("app"));
    press(&mut app, KeyCode::Esc);
    answer_lead(
        &mut app,
        Asked::Start,
        Ok(Response::LeadStarted {
            projects: Vec::new(),
        }),
    );
    assert!(app.console.is_none(), "nobody is there anymore");
    assert_eq!(app.to_session.last(), Some(&Command::Close));
}

#[test]
fn every_key_but_ctrl_g_goes_to_the_lead() {
    let mut app = talking();
    for key in ['c', 'd', 'q', 'i', ' ', '?', ':'] {
        press(&mut app, KeyCode::Char(key));
    }
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Enter);
    assert_eq!(typed(&mut app), b"cdqi ?:\x1b\r");
    app.event(Event::Paste("pasted".to_owned()));
    assert_eq!(typed(&mut app), b"pasted");
    assert!(app.menu.is_none() && app.help.is_none());

    press(&mut app, control('c'));
    assert_eq!(typed(&mut app), b"\x03");
    assert_eq!(said(&app), "ctrl+c went to the lead. ctrl+g stops typing.");
    press(&mut app, control('п'));
    assert_eq!(typed(&mut app), b"");
    assert_eq!(said(&app), letter_hint());

    press(&mut app, control('g'));
    assert_eq!((phase(&app), said(&app)), (&Phase::Beside, ""));
    assert_eq!(typed(&mut app), b"");
    app.event(Event::Paste("pasted".to_owned()));
    assert_eq!(typed(&mut app), b"", "nobody types");

    press(&mut app, control('g'));
    assert_eq!(typed(&mut app), b"\x07");
    assert_eq!(phase(&app), &Phase::Typing);
    press(&mut app, control('g'));
    press(&mut app, KeyCode::Char('i'));
    app.help = Some(crate::help::Topic::Lead);
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(typed(&mut app), b"");
}

#[test]
fn the_buttons_of_the_last_row_do_what_they_say() {
    let mut app = talking();
    shown(&mut app);
    let at = app.hits.button(KeyCode::Enter).unwrap();
    click(&mut app, (at.x, at.y));
    assert_eq!(typed(&mut app), b"\r");
    let at = app.hits.button(control('g')).unwrap();
    click(&mut app, (at.x, at.y));
    assert_eq!(phase(&app), &Phase::Beside);
    assert_eq!(typed(&mut app), b"");
}

#[test]
fn what_a_lead_draws_and_asks_the_terminal_for_stays_inside_its_frame() {
    let mut app = talking();
    let before = shown(&mut app);
    // It moves far away, sets the title, changes the size, and has the clipboard written.
    app.clipboard = Clipboard::default();
    print_lead(
        &mut app,
        "\x1b[2J\x1b[999;999H\x1b]0;title\x07\x1b[8;90;300t\x1b]52;c;c2VjcmV0\x07\x1b[1;1Hinside",
    );
    let after = shown(&mut app);
    assert!(after.contains("inside"), "{after}");
    let frame = |screen: &str| -> Vec<String> {
        let rows = screen.lines();
        rows.map(|row| row.chars().take(5).collect()).collect()
    };
    assert_eq!(frame(&before), frame(&after));
    assert_eq!(app.to_session, []);
    assert_eq!(app.bottom, Bottom::Keys, "nothing was copied");
}

#[test]
fn what_is_selected_in_a_lead_that_has_the_mouse_reaches_the_clipboard() {
    let mut app = talking();
    app.clipboard.copies = true;
    print_lead(&mut app, "\x1b[?1000h");
    shown(&mut app);
    let area = app.hits.text(Place::Agent).unwrap();
    let copies = "\x1b]52;c;c2VjcmV0\x07";
    mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        (area.x, area.y),
    );
    print_lead(&mut app, copies);
    assert_eq!(app.bottom, Bottom::Keys, "the button was not released");
    mouse(
        &mut app,
        MouseEventKind::Up(MouseButton::Left),
        (area.x, area.y),
    );
    assert!(!typed(&mut app).is_empty(), "the lead gets the mouse");
    print_lead(&mut app, copies);
    assert!(said(&app).starts_with("Sent 1 line"), "{:?}", app.bottom);
    app.bottom = Bottom::Keys;
    print_lead(&mut app, copies);
    assert_eq!(app.bottom, Bottom::Keys, "once for each release");
}

#[test]
fn a_click_in_the_terminal_types_again_and_the_wheel_scrolls_it() {
    let mut app = beside();
    let lines = numbered("printed", 99).replace('\n', "\r\n");
    print_lead(&mut app, lines.trim_end());
    shown(&mut app);
    let area = app.hits.text(Place::Agent).unwrap();
    let at = (area.x + 1, area.y + 1);
    mouse(&mut app, MouseEventKind::ScrollUp, at);
    let screen = shown(&mut app);
    assert!(screen.contains("↓ 3 more"), "{screen}");
    mouse(&mut app, MouseEventKind::ScrollDown, at);
    assert!(!shown(&mut app).contains('↓'));
    mouse(&mut app, MouseEventKind::ScrollUp, at);
    assert_eq!(phase(&app), &Phase::Beside);
    click(&mut app, at);
    assert_eq!(phase(&app), &Phase::Typing);
    press(&mut app, KeyCode::Char('x'));
    assert!(!shown(&mut app).contains('↓'));
}

#[test]
fn the_text_of_the_terminal_can_be_selected() {
    let mut app = beside();
    app.clipboard.copies = true;
    shown(&mut app);
    let area = app.hits.text(Place::Agent).unwrap();
    let drag = |app: &mut App, from: (u16, u16), to: (u16, u16)| {
        mouse(app, MouseEventKind::Down(MouseButton::Left), from);
        mouse(app, MouseEventKind::Drag(MouseButton::Left), to);
        let place = app.selection.as_ref().map(|it| it.place);
        mouse(app, MouseEventKind::ScrollDown, to);
        mouse(app, MouseEventKind::Up(MouseButton::Left), to);
        place
    };
    let place = drag(&mut app, (area.x, area.y), (area.x + 4, area.y));
    assert_eq!(place, Some(Place::Agent));
    assert!(said(&app).starts_with("Sent 1 line"));

    // What is behind the selection stays where it was scrolled to.
    let mut app = beside();
    app.clipboard.copies = true;
    print_lead(
        &mut app,
        numbered("printed", 99).replace('\n', "\r\n").trim_end(),
    );
    shown(&mut app);
    let area = app.hits.text(Place::Agent).unwrap();
    let to = (area.x + 4, area.y);
    mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        (area.x, area.y),
    );
    mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), to);
    mouse(&mut app, MouseEventKind::ScrollUp, to);
    mouse(&mut app, MouseEventKind::Up(MouseButton::Left), to);
    assert!(open_lead(&app).parser.screen().scrollback() > 0);

    // One that asked for the mouse selects by itself.
    let mut app = talking();
    app.clipboard.copies = true;
    print_lead(&mut app, "\x1b[?1000h");
    shown(&mut app);
    let place = drag(&mut app, (area.x, area.y), (area.x + 4, area.y));
    assert_eq!(place, None);
}

#[test]
fn leaving_lets_the_program_run_on_and_goes_back_to_where_i_was_pressed() {
    for from_the_list in [false, true] {
        let mut app = shop_board(Scheme::Plain, SIZE);
        if from_the_list {
            app.give_the_list_the_keys();
        }
        talk_to_lead(&mut app, name("app"), SIZE, "ready");
        assert_eq!(app.top(), Top::Console);
        press(&mut app, control('g'));
        press(&mut app, KeyCode::Char('q'));

        assert!(app.console.is_none());
        assert_eq!(app.list_has_keys(), from_the_list);
        assert_eq!(app.to_session, [Command::Close]);
        assert!(lead_asks(&mut app).is_empty(), "nothing ends the program");
        let expected = "The lead of app is still there. i goes back to it.";
        assert_eq!(said(&app), expected);
        // The program goes on with what is on its screen.
        app.to_session.clear();
        talk_to_lead(&mut app, name("app"), SIZE, "still ready");
        assert!(shown(&mut app).contains("still ready"));
    }
}

#[test]
fn a_click_beside_the_conversation_and_on_its_cross_leaves_it() {
    for at_the_cross in [false, true] {
        let mut app = talking();
        shown(&mut app);
        let (_, cross) = app.hits.window();
        let at = if at_the_cross {
            (cross.x + 1, cross.y)
        } else {
            (0, SIZE.1 - 1)
        };
        click(&mut app, at);
        assert!(app.console.is_none(), "{at:?}");
    }
}

#[test]
fn another_client_with_another_size_changes_only_what_is_inside_the_frame() {
    let mut app = talking();
    shown(&mut app);
    let area = app.hits.text(Place::Agent).unwrap();
    // The other one is smaller, and then larger than this one.
    for (rows, cols) in [(10, 40), (90, 200)] {
        tell_lead(&mut app, resized(rows, cols));
        assert_eq!(phase(&app), &Phase::Typing);
        let line = "x".repeat(300);
        print_lead(&mut app, &format!("\x1b[2J\x1b[1;1H{line}"));
        let screen = shown(&mut app);
        let first = screen.lines().nth(usize::from(area.y)).unwrap();
        let drawn = first.matches('x').count();
        assert_eq!(drawn, usize::from(cols.min(area.width)), "{screen}");
        assert!(first.contains('┃'), "{first}");
        // The size of the daemon is that of the client that asked last: this one asks for nothing.
        assert_eq!(app.to_session, []);
        assert_eq!(app.bottom, Bottom::Keys);
    }

    // Only another size of this window does.
    screen(&mut app, (100, 30));
    app.settle_console();
    let area = app.hits.text(Place::Agent).unwrap();
    let size = terminal(area.height, area.width);
    assert_eq!(app.to_session, [Command::Resize(size)]);
}

#[test]
fn what_is_clicked_while_the_user_types_is_not_typed() {
    let mut app = talking();
    shown(&mut app);
    let help = app.hits.button(KeyCode::Char('?')).unwrap();
    click(&mut app, (help.x, help.y));
    assert_eq!(typed(&mut app), b"");
    assert!(app.help.is_some());

    let mut app = talking();
    app.press(Press::Do(KeyAction::Clear));
    assert_eq!(typed(&mut app), b"");
    assert!(open_lead(&app).is_ending);
}

/// A person can give what clears a conversation a key that the program of the lead knows too.
#[test]
fn a_ctrl_key_that_was_meant_for_the_lead_does_nothing_once_it_is_gone() {
    let mut app = talking();
    let file = Look::Text("[keys.lead]\nclear = \"ctrl+l\"\n".to_owned());
    app.settings_changed(&file);
    tell_lead(&mut app, ended());
    app.asks.clear();
    let key = KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL);
    app.event(Event::Key(key));
    assert_eq!(said(&app), "The lead is gone, so it did not get this.");
    assert!(app.asks.is_empty());

    pauses(&mut app);
    app.event(Event::Key(key));
    assert!(
        !app.asks.is_empty() || app.bottom.asks(),
        "{:?}",
        app.bottom
    );
}

/// `docs/terminal-ui/keys.md#two-keys-one-after-the-other`
#[test]
fn the_first_of_two_keys_that_was_meant_for_the_lead_waits_for_no_second_one() {
    let two = "[keys.lead]\nback = \"ctrl+x q\"\n[keys.board]\napprove = \"ctrl+x a\"\n";
    let file = Look::Text(two.to_owned());
    let key = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL);
    let mut starts = shop_board(Scheme::Plain, SIZE);
    starts.open_lead(name("app"));
    let mut ends = talking();
    tell_lead(&mut ends, ended());
    for (mut app, why) in [
        (
            starts,
            "The lead is not there yet, so it did not get this. esc goes back.",
        ),
        (ends, "The lead is gone, so it did not get this."),
    ] {
        app.settings_changed(&file);
        app.event(Event::Key(key));
        assert_eq!(said(&app), why);
        press(&mut app, KeyCode::Char('q'));
        assert!(app.console.is_some(), "{why}");
    }
}

/// The button is one for what the person types.
#[test]
fn a_click_on_enter_sends_what_was_typed_also_if_two_keys_begin_with_it() {
    let mut app = talking();
    let file = Look::Text("[keys.lead]\nclear = \"enter x\"\n".to_owned());
    app.settings_changed(&file);
    type_keys(&mut app, "check");
    typed(&mut app);
    shown(&mut app);
    let does = Does::Key(KeyCode::Enter.into());
    let mut places = app.hits.places.iter().rev();
    let (area, _) = *places.find(|(_, it)| *it == does).unwrap();
    mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        (area.x, area.y),
    );
    assert_eq!(typed(&mut app), b"\r");
    type_keys(&mut app, "x");
    assert_eq!(typed(&mut app), b"x");
}

#[test]
fn what_is_typed_on_after_the_lead_is_gone_does_nothing() {
    let gone = "The lead is gone, so it did not get this.";
    let ends: [fn(&mut App); 2] = [
        |app| tell_lead(app, ended()),
        |app| tell_projects(app, &["api", "website", "docs"], &[]),
    ];
    for ends in ends {
        let mut app = talking();
        ends(&mut app);
        let before = app.top();
        let expected = if app.console.is_some() {
            gone.to_owned()
        } else {
            said(&app).to_owned()
        };
        assert_ne!(expected, "");
        app.asks.clear();
        // All of the letters take longer than the pause.
        for letter in "check the coupon q".chars() {
            app.clock += Duration::from_millis(600);
            press(&mut app, KeyCode::Char(letter));
            assert_eq!(said(&app), expected);
        }
        app.event(Event::Paste("q".to_owned()));
        assert_eq!(app.top(), before);
        assert!(app.asks.is_empty());
        pauses(&mut app);
        press(&mut app, KeyCode::Char('?'));
        assert!(
            app.help.is_some(),
            "after a pause, the keys are those of the UI"
        );
    }

    // Who does not type means the UI at once.
    let mut app = beside();
    tell_lead(&mut app, ended());
    press(&mut app, KeyCode::Char('c'));
    assert!(open_lead(&app).is_ending);
}

fn listed_ways(app: &App) -> [Option<String>; 2] {
    let entries = app.sections().into_iter().flat_map(|it| it.entries);
    let entries: Vec<_> = entries.collect();
    ["i", "q"].map(|label| {
        let entry = entries.iter().find(|it| it.label == label);
        entry.map(|it| it.name.clone())
    })
}

#[test]
fn space_lists_what_is_true_of_the_conversation() {
    let goes_on = "Back, the lead goes on";
    let cases = [
        (Phase::Beside, "Type to the lead", goes_on),
        (Phase::Ended, "Start the lead again", "Back"),
    ];
    let mut app = beside();
    for (stands, i, q) in cases {
        app.console.as_mut().unwrap().phase = stands;
        let expected = [i, q].map(|it| Some(it.to_owned()));
        assert_eq!(listed_ways(&app), expected, "{:?}", phase(&app));
    }
}

#[test]
fn an_ended_conversation_can_be_cleared_and_one_that_starts_cannot() {
    let mut app = talking();
    tell_lead(&mut app, ended());
    app.asks.clear();
    pauses(&mut app);
    press(&mut app, KeyCode::Char('c'));
    assert!(open_lead(&app).is_ending);

    let mut app = shop_board(Scheme::Plain, SIZE);
    app.asks.clear();
    app.open_lead(name("app"));
    answer_lead(
        &mut app,
        Asked::Start,
        Ok(Response::LeadStarted {
            projects: Vec::new(),
        }),
    );
    tell_lead(&mut app, lost());
    press(&mut app, KeyCode::Char('c'));
    assert_eq!(said(&app), "The lead has not started yet.");
    assert!(!open_lead(&app).is_ending);
}

#[test]
fn what_is_pasted_before_the_lead_is_there_is_not_lost_in_silence() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.open_lead(name("app"));
    app.event(Event::Paste("check the coupon".to_owned()));
    let expected = "The lead is not there yet, so it did not get this. esc goes back.";
    assert_eq!(said(&app), expected);
}

#[test]
fn the_help_over_a_lead_that_starts_has_its_keys() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.open_lead(name("app"));
    app.open_help();
    press(&mut app, KeyCode::Char('q'));
    assert!(app.help.is_none() && app.console.is_some());
}

#[test]
fn enter_beside_the_lead_types_nothing_and_a_letter_without_a_meaning_says_nothing() {
    let mut app = beside();
    typed(&mut app);
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(app.bottom, Bottom::Keys);
    press(&mut app, KeyCode::Enter);
    assert_eq!(phase(&app), &Phase::Typing);
    assert_eq!(typed(&mut app), b"");
}

#[test]
fn a_lead_that_is_gone_has_neither_the_mouse_nor_ctrl_g() {
    let mut app = talking();
    print_lead(&mut app, "\x1b[?1000h");
    assert!(open_lead(&app).has_the_mouse());
    tell_lead(&mut app, ended());
    assert!(!open_lead(&app).has_the_mouse());
    pauses(&mut app);
    app.asks.clear();
    press(&mut app, control('g'));
    assert_eq!(phase(&app), &Phase::Ended);
    assert!(app.asks.is_empty());
}

#[test]
fn alt_with_a_letter_is_not_ctrl() {
    let mut app = beside();
    print_lead(&mut app, &numbered("printed", 99).replace('\n', "\r\n"));
    shown(&mut app);
    press(
        &mut app,
        KeyEvent::new(KeyCode::Char('u'), KeyModifiers::ALT),
    );
    assert_eq!(open_lead(&app).parser.screen().scrollback(), 0);
}

#[test]
fn a_key_that_is_released_types_nothing() {
    let mut app = talking();
    typed(&mut app);
    let mut key = KeyEvent::from(KeyCode::Char('x'));
    key.kind = KeyEventKind::Release;
    app.event(Event::Key(key));
    assert_eq!(typed(&mut app), b"");
}

#[test]
fn a_list_of_the_keys_closes_once_it_has_other_keys() {
    let mut app = beside();
    press(&mut app, KeyCode::Char(' '));
    print_lead(&mut app, "more");
    assert!(app.menu.is_some());
    tell_lead(&mut app, ended());
    assert_eq!(app.menu, None);

    let mut app = beside();
    press(&mut app, KeyCode::Char(' '));
    tell_projects(&mut app, &["api", "website", "docs"], &[]);
    assert_eq!(app.menu, None);
}

#[test]
fn a_click_types_nothing_to_a_lead_that_is_being_cleared() {
    let mut app = beside();
    press(&mut app, KeyCode::Char('c'));
    shown(&mut app);
    let area = app.hits.text(Place::Agent).unwrap();
    click(&mut app, (area.x, area.y));
    assert_eq!(phase(&app), &Phase::Beside);
}

#[test]
fn another_project_that_leaves_nook_does_not_close_the_conversation() {
    let mut app = grouped(Scheme::Plain);
    app.show(&name("website"));
    talk_to_lead(&mut app, name("app"), SIZE, "ready");
    let groups: &[(&str, &str, &[&str])] = &[("shop", "shop", &["app", "api"])];
    tell_projects(&mut app, &["app", "api", "docs"], groups);
    assert!(app.console.is_some());
    assert_eq!(app.to_session, []);
}

#[test]
fn what_comes_from_an_earlier_start_does_not_count() {
    let mut app = talking();
    let before = open_lead(&app).number;
    tell_lead(&mut app, ended());
    pauses(&mut app);
    press(&mut app, KeyCode::Char('i'));
    app.session(Update {
        number: before,
        what: lost(),
    });
    assert_eq!(phase(&app), &Phase::Starting);
    let screen = shown(&mut app);
    assert!(!screen.contains("No way"), "{screen}");
}

#[test]
fn the_help_opens_at_the_lead_and_space_lists_the_keys() {
    let mut app = beside();
    press(&mut app, KeyCode::Char('?'));
    assert_eq!(app.top(), Top::Help(crate::help::Topic::Lead));
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char(' '));
    assert_eq!(app.top(), Top::Menu);
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('ш'));
    assert_eq!(said(&app), letter_hint());
}

#[test]
fn a_lead_that_cannot_start_says_why_and_closes() {
    for (got, says) in [
        (Err("no agent can talk"), "no agent can talk"),
        (Ok(Response::FinishRequested), "answer"),
    ] {
        let mut app = shop_board(Scheme::Plain, SIZE);
        app.asks.clear();
        app.open_lead(name("app"));
        type_keys(&mut app, "do check");
        answer_lead(&mut app, Asked::Start, got);
        let told = said(&app).to_owned();
        let begins = "The lead of app did not start: ";
        assert!(told.starts_with(begins) && told.contains(says), "{told}");
        assert!(app.console.is_none() && attached(&mut app).is_none());
        // The rest of what the user types does nothing to a task.
        type_keys(&mut app, "coupon q");
        assert!(app.asks.is_empty() && app.form.is_none());
        assert_eq!(said(&app), told);
    }
}

#[test]
fn a_program_that_ends_leaves_its_screen_there_and_i_starts_it_again() {
    let mut app = talking();
    print_lead(&mut app, "\r\nthe last words");
    tell_lead(&mut app, ended());
    app.asks.clear();
    let screen = shown(&mut app);
    for word in ["the last words", "Its program has ended", "i Start again"] {
        assert!(screen.contains(word), "{word}: {screen}");
    }
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(typed(&mut app), b"");

    pauses(&mut app);
    press(&mut app, KeyCode::Char('i'));
    answer_lead(
        &mut app,
        Asked::Start,
        Ok(Response::LeadStarted {
            projects: Vec::new(),
        }),
    );
    shown(&mut app);
    app.settle_console();
    assert!(attached(&mut app).is_some());
}

fn has_daemon(app: &mut App, project: &str, link: Link) {
    app.spaces.by_project_mut(&name(project)).unwrap().link = link;
}

#[test]
fn a_way_that_is_lost_is_tried_again_once_the_daemon_is_back_and_said_once() {
    let mut app = talking();
    tell_lead(&mut app, lost());
    assert_eq!(said(&app), "No way to the lead: the daemon stopped");
    assert!(shown(&mut app).contains("No way to the lead, trying again"));
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(typed(&mut app), b"");
    assert!(said(&app).contains("did not get this"), "{}", said(&app));
    app.settle_console();
    assert!(attached(&mut app).is_none());

    has_daemon(&mut app, "app", Link::Lost("gone".to_owned()));
    app.clock += AGAIN_AFTER;
    app.settle_console();
    assert!(attached(&mut app).is_none());
    has_daemon(&mut app, "app", Link::Live);
    app.settle_console();
    assert!(attached(&mut app).is_some());
    app.settle_console();
    assert!(attached(&mut app).is_none(), "it is on its way");

    app.bottom = Bottom::Keys;
    tell_lead(&mut app, lost());
    assert_eq!(said(&app), "");
    app.clock += AGAIN_AFTER;
    app.settle_console();
    assert!(attached(&mut app).is_some());

    tell_lead(&mut app, resized(20, 80));
    print_lead(&mut app, "all of it again");
    assert_eq!(said(&app), "The lead is back.");
    let screen = shown(&mut app);
    assert!(screen.contains("all of it again"), "{screen}");
    assert!(!screen.contains("ready"), "it was printed again: {screen}");
}

#[test]
fn a_lead_that_ended_with_the_daemon_is_not_attached_to_again() {
    let mut app = talking();
    tell_lead(&mut app, lost());
    app.clock += AGAIN_AFTER;
    app.settle_console();
    assert!(attached(&mut app).is_some());
    let refusal = Response::Error {
        code: nook_protocol::protocol::ErrorCode::RequestFailed,
        message: "the lead of app does not run".to_owned(),
    };
    tell_lead(&mut app, What::Message(refusal));
    assert_eq!(phase(&app), &Phase::Ended);
    assert!(said(&app).contains("does not run"), "{}", said(&app));
    app.clock += AGAIN_AFTER;
    app.settle_console();
    assert!(attached(&mut app).is_none());
}

#[test]
fn c_clears_the_conversation_and_what_could_not_be_cleared_goes_on() {
    let mut app = beside();
    app.asks.clear();
    press(&mut app, KeyCode::Char('c'));
    assert!(shown(&mut app).contains("Clearing the conversation"));
    // What the answer says is said only once.
    press(&mut app, KeyCode::Char('q'));
    assert!(app.console.is_some());
    answer_lead(&mut app, Asked::End, Err("its program does not end"));
    assert_eq!(phase(&app), &Phase::Beside);
    assert_eq!(said(&app), "It is not cleared: its program does not end");

    press(&mut app, KeyCode::Char('c'));
    let mut gone = app.clone();
    let cleared = Response::LeadCleared { was_there: true };
    answer_lead(&mut app, Asked::End, Ok(cleared));
    assert!(app.console.is_none());
    assert_eq!(app.to_session.last(), Some(&Command::Close));
    let expected = "The conversation with the lead of app is cleared.";
    assert!(said(&app).contains(expected), "{}", said(&app));

    let asks = gone.asks.clone();
    tell_projects(&mut gone, &["api", "website", "docs"], &[]);
    assert!(gone.console.is_some());
    gone.asks = asks;
    answer_lead(&mut gone, Asked::End, Err("no answer"));
    assert!(gone.console.is_none());
}

/// Who types on right after `i` means the lead, and `c` or `q` in that text is no key.
#[test]
fn what_is_typed_before_the_lead_is_there_does_nothing() {
    let opens = || {
        let mut app = shop_board(Scheme::Plain, SIZE);
        app.asks.clear();
        app.open_lead(name("app"));
        type_keys(&mut app, "do check");
        let expected = "The lead is not there yet, so it did not get this. esc goes back.";
        assert_eq!(said(&app), expected);
        app.event(Event::Paste("q".to_owned()));
        let screen = shown(&mut app);
        assert!(screen.contains("esc Back"), "{screen}");
        assert!(!screen.contains("q Back"), "{screen}");
        app
    };
    let mut app = opens();
    answer_lead(
        &mut app,
        Asked::Start,
        Ok(Response::LeadStarted {
            projects: Vec::new(),
        }),
    );
    type_keys(&mut app, "cq");
    tell_lead(&mut app, resized(20, 80));
    assert_eq!(typed(&mut app), b"");
    type_keys(&mut app, "cq");
    assert_eq!(typed(&mut app), b"cq");

    // The keys that are no text work at once.
    let mut app = opens();
    app.open_help();
    press(&mut app, KeyCode::Char('q'));
    assert!(app.help.is_some() && app.console.is_some());
    let mut app = opens();
    press(&mut app, KeyCode::Esc);
    assert!(app.console.is_none());
}

#[test]
fn the_keys_scroll_the_terminal() {
    let mut app = beside();
    let lines = numbered("printed", 99).replace('\n', "\r\n");
    print_lead(&mut app, lines.trim_end());
    shown(&mut app);
    let back = |app: &App| open_lead(app).parser.screen().scrollback();
    press(&mut app, KeyCode::Char('k'));
    press(&mut app, KeyCode::Char('k'));
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(back(&app), 1);
    press(&mut app, control('u'));
    let rows = open_lead(&app).size.unwrap().rows.get();
    assert_eq!(back(&app) - 1, usize::from(rows / 2));
    press(&mut app, control('d'));
    assert_eq!(back(&app), 1);
    press(&mut app, KeyCode::Char('g'));
    assert!(shown(&mut app).contains("printed 1 "));
    press(&mut app, KeyCode::Char('G'));
    assert_eq!(back(&app), 0);
}

#[test]
fn only_the_project_that_leaves_nook_closes_the_conversation_with_its_lead() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    talk_to_lead(&mut app, name("api"), SIZE, "ready");
    let projects = ["app", "api", "website", "docs"];
    tell_projects(&mut app, &projects, &[("shop", "The shop", &["app"])]);
    let screen = shown(&mut app);
    let title = "The lead of api";
    assert!(
        screen.contains(title) && screen.contains("ready"),
        "{screen}"
    );
    app.to_session.clear();
    tell_projects(
        &mut app,
        &["app", "website", "docs"],
        &[("shop", "The shop", &["app"])],
    );
    assert!(app.console.is_none());
    assert_eq!(app.to_session, [Command::Close]);
    let expected = "The project api is gone, and so the conversation with its lead is closed.";
    assert_eq!(said(&app), expected);
}

#[test]
fn the_cursor_is_where_the_lead_has_it_while_the_user_types() {
    let cursor = |app: &mut App| {
        let mut terminal = render_at(app, now(), SIZE);
        terminal.get_cursor_position().unwrap()
    };
    let mut app = grouped(Scheme::Plain);
    talk_to_lead(&mut app, name("app"), SIZE, "one\r\nready");
    let area = app.hits.text(Place::Agent).unwrap();
    let at = cursor(&mut app);
    assert_eq!((at.x, at.y), (area.x + 5, area.y + 1));
    let elsewhere = |app: &mut App| {
        let at = cursor(app);
        assert_ne!((at.x, at.y), (area.x + 5, area.y + 1));
    };
    print_lead(&mut app, "\x1b[?25l");
    elsewhere(&mut app);
    print_lead(&mut app, "\x1b[?25h");
    press(&mut app, control('g'));
    elsewhere(&mut app);
}

#[test]
fn a_long_name_leaves_the_buttons_in_view() {
    let size = (80, 24);
    let mut app = grouped(Scheme::Plain);
    talk_to_lead(&mut app, name("app"), size, "ready");
    let label = "検索結果\u{1b}と a project with a name that is much too long for a frame of 80";
    app.console.as_mut().unwrap().label = label.to_owned();
    let screen = screen(&mut app, size);
    for wanted in [
        "◆  The lead of 検索結果",
        " ✕ ",
        " ? ",
        "ctrl+g Stop typing",
    ] {
        assert!(screen.contains(wanted), "{wanted}: {screen}");
    }
    assert!(!screen.contains('\u{1b}'));
}

/// The lead of `shop`, which has `app` and `api`.
fn of_shop(at_its_start: &[&str]) -> App {
    let mut app = grouped(Scheme::Plain);
    app.asks.clear();
    app.open_lead(group("shop"));
    let projects = at_its_start.iter().map(|it| it.parse().unwrap()).collect();
    answer_lead(
        &mut app,
        Asked::Start,
        Ok(Response::LeadStarted { projects }),
    );
    render(&mut app, SIZE.0, SIZE.1);
    let given = attached(&mut app).expect("nobody attached");
    tell_lead(&mut app, What::Message(Response::SessionResized(given)));
    app
}

#[test]
fn the_lead_of_a_group_says_that_the_group_has_changed_since_its_start() {
    let mut app = of_shop(&["app", "api"]);
    let screen = shown(&mut app);
    assert!(screen.contains("◆  The lead of shop"), "{screen}");
    assert!(!screen.contains("changed after"), "{screen}");

    tell_groups(&mut app, &[("shop", "Market", &["app", "api", "docs"])]);
    let screen = shown(&mut app);
    assert!(screen.contains("◆  The lead of Market"), "{screen}");
    let says = "The group changed after its start with app, api";
    assert!(screen.contains(says), "{screen}");
    tell_lead(&mut app, ended());
    assert!(!shown(&mut app).contains(says), "the next one knows it");

    let screen = shown(&mut of_shop(&["app", "gone"]));
    assert!(screen.contains("its start with app, gone"), "{screen}");
}

#[test]
fn a_conversation_closes_when_its_group_is_gone() {
    let mut app = of_shop(&["app", "api"]);
    tell_groups(&mut app, &[]);
    assert!(app.console.is_none());
    let says = "The group shop is gone, and so the conversation with its lead is closed.";
    assert_eq!(said(&app), says);
}

#[test]
fn the_lead_of_a_group_is_cleared_as_one() {
    let mut app = of_shop(&["app", "api"]);
    press(&mut app, KeyCode::Char('c'));
    app.console_event(&Event::Key(control('g')));
    app.asks.clear();
    press(&mut app, KeyCode::Char('c'));
    let of = LeadOf::Group("shop".parse().unwrap());
    let asked: Vec<_> = lead_asks(&mut app).into_iter().map(|(_, it)| it).collect();
    assert_eq!(asked, [Request::ClearLead { of }]);
}
