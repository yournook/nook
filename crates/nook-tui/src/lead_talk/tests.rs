use std::time::Duration;

use nook_core::protocol::{ClearedLead, Lead, LeadState, LeadStatus, Request, Response};
use nook_core::terminal::TerminalSize;
use nook_core::ui_settings::{KeyAction, Look};
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};

use super::{Asked, Over, Phase};
use crate::app::{App, Bottom, Link};
use crate::clipboard::Clipboard;
use crate::fixtures::*;
use crate::input::{LETTER_HINT, Top};
use crate::keys::Press;
use crate::parts::control;
use crate::select::Place;
use crate::session::{Command, Update, What};
use crate::theme::Scheme;
use crate::ui::Does;

const SIZE: (u16, u16) = (120, 34);

fn shown(app: &mut App) -> String {
    screen(app, SIZE)
}

/// The group `shop` with `app` and `api`, in a conversation with its lead.
fn talking() -> App {
    let mut app = shop_board(Scheme::Plain, SIZE);
    let lead = lead_of_projects(&["app", "api"]);
    talk_to_lead(&mut app, of_group("shop"), SIZE, (lead, "ready"));
    app
}

/// The same after `ctrl+g`.
fn beside() -> App {
    let mut app = talking();
    press(&mut app, control('g'));
    app
}

/// Lets the user see that the lead is gone, so that the next key is meant for the UI.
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
    let mut app = with_marks(Scheme::Plain);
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
    app.open_lead(of_group("shop"));

    let screen = shown(&mut app);
    assert!(screen.contains("◆  the lead of the group shop"), "{screen}");
    assert!(screen.contains("the lead starts…"), "{screen}");
    // Before the program runs, there is nothing to attach to.
    assert_eq!(app.to_session, []);
    let asked: Vec<Request> = app.asks.iter().map(request).collect();
    let lead = of_group("shop");
    assert_eq!(asked, [Request::StartLead { lead: lead.clone() }]);

    let now = lead_of_projects(&["app", "api"]);
    answer_lead(&mut app, Asked::Start, Ok(Response::Lead(now)));
    shown(&mut app);
    let area = app.hits.text(Place::Agent).unwrap();
    let size = terminal(area.height, area.width);
    let number = open_lead(&app).number;
    let opens = Command::OpenLead { number, lead, size };
    assert_eq!(app.to_session, [opens]);
    app.to_session.clear();
    app.settle_lead();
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
        crate::asker::Want::Daemon(request) => (**request).clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_lead_that_cannot_start_says_all_of_why_and_i_tries_again() {
    let why = "no agent of docs can be the lead; add `interactive_args` to an agent of kind \
               claude or codex in nook.toml, and trust that file, so that this long sentence ends";
    let mut app = grouped(Scheme::Plain);
    app.show(&name("docs"));
    render(&mut app, 80, 24);
    type_keys(&mut app, "ip");
    answer_lead(&mut app, Asked::Start, Err(why));

    let screen = in_one_line(&screen(&mut app, (80, 24)));
    for word in [
        "did not start",
        "No agent of docs",
        "this long sentence ends",
        "i tries again",
    ] {
        assert!(screen.contains(word), "{word}: {screen}");
    }
    assert_eq!(app.to_session, []);
    // It is not asked for by itself, but the user can.
    later(&mut app);
    assert!(app.asks.is_empty());
    press(&mut app, KeyCode::Char('i'));
    assert_eq!(phase(&app), &Phase::Starting);
    let now = lead_of_projects(&["docs"]);
    answer_lead(&mut app, Asked::Start, Ok(Response::Lead(now)));
    assert_eq!(phase(&app), &Phase::Attaching);
}

#[test]
fn an_answer_of_another_kind_is_said_and_starts_nothing() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.asks.clear();
    app.open_lead(of_group("shop"));
    answer_lead(&mut app, Asked::Start, Ok(Response::FinishRequested));
    assert!(matches!(phase(&app), Phase::Over(Over::Refused(_))));
}

#[test]
fn with_a_daemon_of_another_version_no_conversation_opens() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.asks.clear();
    app.spaces.shown_mut().link = Link::OtherVersion;
    app.open_lead(of_group("shop"));
    assert!(app.lead.is_none() && app.asks.is_empty());
    assert!(said(&app).contains("another version"), "{}", said(&app));
}

#[test]
fn who_left_before_the_start_was_refused_is_told_why() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.asks.clear();
    app.open_lead(of_project("app"));
    press(&mut app, KeyCode::Esc);
    assert!(app.lead.is_none());
    answer_lead(&mut app, Asked::Start, Err("the disk is full"));
    assert_eq!(
        said(&app),
        "The lead of app did not start: the disk is full"
    );

    app.open_lead(of_project("app"));
    press(&mut app, KeyCode::Esc);
    let now = lead_of_projects(&["app"]);
    answer_lead(&mut app, Asked::Start, Ok(Response::Lead(now)));
    assert!(app.lead.is_none(), "nobody is there anymore");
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
    assert_eq!(said(&app), LETTER_HINT);

    press(&mut app, control('g'));
    assert_eq!((phase(&app), said(&app)), (&Phase::Beside, ""));
    assert_eq!(typed(&mut app), b"");
    app.event(Event::Paste("pasted".to_owned()));
    assert_eq!(typed(&mut app), b"", "nobody types");

    // The second one sends it.
    press(&mut app, control('g'));
    assert_eq!(typed(&mut app), b"\x07");
    assert_eq!(phase(&app), &Phase::Typing);
    // Under the list of keys and the help, the lead gets nothing.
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
    assert!(!shown(&mut app).contains(" more "));
    mouse(&mut app, MouseEventKind::ScrollUp, at);
    assert_eq!(phase(&app), &Phase::Beside);
    click(&mut app, at);
    assert_eq!(phase(&app), &Phase::Typing);
    // Whoever types sees where.
    press(&mut app, KeyCode::Char('x'));
    assert!(!shown(&mut app).contains(" more "));
}

#[test]
fn the_keys_scroll_the_terminal_or_the_notes_whichever_is_shown() {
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

    let said = (1..99).map(|it| format!("note {it}."));
    let now = Lead {
        said: said.collect(),
        ..lead_of_projects(&["app", "api"])
    };
    later(&mut app);
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now)));
    press(&mut app, KeyCode::Char('d'));
    let screen = shown(&mut app);
    assert!(
        screen.contains("note 1.") && !screen.contains("printed"),
        "{screen}"
    );
    assert_eq!(app.to_session, [], "the lead keeps its size");
    press(&mut app, KeyCode::Char('j'));
    assert!(!shown(&mut app).contains("note 1."));
    press(&mut app, KeyCode::Char('G'));
    assert!(shown(&mut app).contains("lists its conversations"));
    press(&mut app, KeyCode::Char('g'));
    assert!(shown(&mut app).contains("note 1."));
    let area = app.hits.place(&Does::Changes).unwrap();
    mouse(
        &mut app,
        MouseEventKind::ScrollDown,
        (area.x + 2, area.y + 2),
    );
    assert!(!shown(&mut app).contains("note 3."));
    assert_eq!(back(&app), 0, "the terminal stays");
    press(&mut app, KeyCode::Char('i'));
    assert!(shown(&mut app).contains("printed 99"));
}

#[test]
fn the_text_of_the_terminal_and_of_the_notes_can_be_selected() {
    let mut app = beside();
    app.clipboard.copies = true;
    shown(&mut app);
    let area = app.hits.text(Place::Agent).unwrap();
    let drag = |app: &mut App, from: (u16, u16), to: (u16, u16)| {
        mouse(app, MouseEventKind::Down(MouseButton::Left), from);
        mouse(app, MouseEventKind::Drag(MouseButton::Left), to);
        let place = app.selection.as_ref().map(|it| it.place);
        // The text can be scrolled meanwhile.
        mouse(app, MouseEventKind::ScrollDown, to);
        mouse(app, MouseEventKind::Up(MouseButton::Left), to);
        place
    };
    let place = drag(&mut app, (area.x, area.y), (area.x + 4, area.y));
    assert_eq!(place, Some(Place::Agent));
    assert!(said(&app).starts_with("Sent 1 line"));

    press(&mut app, control('g'));
    press(&mut app, KeyCode::Char('d'));
    shown(&mut app);
    let area = app.hits.text(Place::Changes).unwrap();
    let place = drag(&mut app, (area.x, area.y), (area.x + 4, area.y));
    assert_eq!(place, Some(Place::Changes));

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
        let lead = lead_of_projects(&["app"]);
        talk_to_lead(&mut app, of_group("shop"), SIZE, (lead.clone(), "ready"));
        assert_eq!(app.top(), Top::Lead);
        press(&mut app, control('g'));
        press(&mut app, KeyCode::Char('q'));

        assert!(app.lead.is_none());
        assert_eq!(app.list_has_keys(), from_the_list);
        assert_eq!(app.to_session, [Command::Close]);
        assert!(lead_asks(&mut app).is_empty(), "nothing ends the program");
        let expected = "The lead of shop is still there. i goes back to it.";
        assert_eq!(said(&app), expected);
        // The program goes on with what is on its screen.
        app.to_session.clear();
        talk_to_lead(&mut app, of_group("shop"), SIZE, (lead, "still ready"));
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
        assert!(app.lead.is_none(), "{at:?}");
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
    app.settle_lead();
    let area = app.hits.text(Place::Agent).unwrap();
    let size = terminal(area.height, area.width);
    assert_eq!(app.to_session, [Command::Resize(size)]);
}

#[test]
fn a_program_that_ends_leaves_its_screen_there_and_why_it_ended_is_asked_at_once() {
    let mut app = talking();
    print_lead(&mut app, "\r\nthe last words");
    tell_lead(&mut app, ended());
    app.settle_lead();
    let now = Lead {
        is_running: false,
        said: vec!["The program ended with exit code 1.".to_owned()],
        ..lead_of_projects(&["app", "api"])
    };
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now.clone())));

    let screen = shown(&mut app);
    for word in [
        "the last words",
        "its program has ended",
        "exit code 1",
        "i start again",
    ] {
        assert!(screen.contains(word), "{word}: {screen}");
    }
    // The keys are not for a program that is gone.
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(typed(&mut app), b"");

    pauses(&mut app);
    press(&mut app, KeyCode::Char('i'));
    let mut asks = lead_asks(&mut app);
    let (then, request) = asks.pop().unwrap();
    assert_eq!(
        request,
        Request::StartLead {
            lead: of_group("shop")
        }
    );
    let got = Ok(crate::asker::Got::Response(Response::Lead(now)));
    app.answered(crate::asker::Answer { then, got });
    shown(&mut app);
    assert!(attached(&mut app).is_some());
}

#[test]
fn a_way_that_is_lost_is_tried_again_once_the_daemon_is_back() {
    let mut app = talking();
    tell_lead(&mut app, lost());
    assert_eq!(said(&app), "No way to the lead: the daemon stopped");
    assert!(shown(&mut app).contains("no way to the lead, trying again"));
    // What is typed does not get lost without a word.
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(typed(&mut app), b"");
    assert!(said(&app).contains("did not get this"), "{}", said(&app));
    // It is not asked at once, or a terminal that refuses would be asked for without an end.
    app.asks.clear();
    app.settle_lead();
    assert!(app.asks.is_empty());

    // Nothing can be asked before the daemon is back.
    let numbers: Vec<u64> = app.spaces.iter().map(|space| space.number).collect();
    for &number in &numbers {
        app.spaces.by_number_mut(number).unwrap().link = Link::Lost("gone".to_owned());
    }
    later(&mut app);
    assert!(app.asks.is_empty());
    app.spaces.by_project_mut(&name("api")).unwrap().link = Link::Live;
    later(&mut app);
    let now = lead_of_projects(&["app", "api"]);
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now.clone())));
    app.settle_lead();
    assert!(attached(&mut app).is_some());
    // An answer while it is on its way does not open another one.
    later(&mut app);
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now)));
    app.settle_lead();
    assert_eq!(attached(&mut app), None);

    tell_lead(&mut app, resized(20, 80));
    print_lead(&mut app, "all of it again");
    assert_eq!(said(&app), "The lead is back.");
    let screen = shown(&mut app);
    assert!(screen.contains("all of it again"), "{screen}");
    assert!(!screen.contains("ready"), "it was printed again: {screen}");
}

#[test]
fn after_a_restart_of_the_daemon_that_ended_the_program_i_goes_on() {
    let mut app = talking();
    tell_lead(&mut app, lost());
    later(&mut app);
    let now = Lead {
        is_running: false,
        ..lead_of_projects(&["app", "api"])
    };
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now)));
    assert_eq!(phase(&app), &Phase::Over(Over::Ended));
    app.settle_lead();
    assert_eq!(attached(&mut app), None);
}

#[test]
fn a_daemon_that_cannot_say_how_the_lead_stands_does_not_close_the_conversation() {
    let mut app = talking();
    later(&mut app);
    answer_lead(&mut app, Asked::Show, Err("the settings cannot be read"));
    assert_eq!(phase(&app), &Phase::Typing);
    let screen = shown(&mut app);
    assert!(screen.contains("the settings cannot be read"), "{screen}");
    assert!(screen.contains("ready"), "{screen}");
    // It is asked again, and then nothing is wrong anymore.
    later(&mut app);
    let now = lead_of_projects(&["app", "api"]);
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now)));
    assert!(!shown(&mut app).contains("cannot be read"));
}

#[test]
fn how_the_lead_stands_is_asked_every_few_seconds_and_once_at_a_time() {
    let mut app = talking();
    app.settle_lead();
    assert!(app.asks.is_empty(), "it was just asked");
    later(&mut app);
    assert_eq!(app.asks.len(), 1);
    let first = app.asks.clone();
    app.clock += Duration::from_mins(1);
    app.settle_lead();
    assert_eq!(app.asks.len(), first.len(), "nobody answered yet");
}

#[test]
fn a_conversation_that_was_cleared_somewhere_else_says_so() {
    // Another one has begun already.
    let mut app = talking();
    later(&mut app);
    let now = Lead {
        conversation: 2,
        ..lead_of_projects(&["app"])
    };
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now.clone())));
    assert_eq!(phase(&app), &Phase::Over(Over::Replaced));
    assert_eq!(app.to_session, [Command::Close]);
    let screen = shown(&mut app);
    for word in [
        "Conversation 1 is over, for example because somebody cleared it",
        "On the board of shop, v lists it and enter opens it.",
        "i goes to the next one, and begins it if nobody has",
    ] {
        assert!(screen.contains(word), "{word}: {screen}");
    }
    app.asks.clear();
    pauses(&mut app);
    press(&mut app, KeyCode::Char('i'));
    answer_lead(&mut app, Asked::Start, Ok(Response::Lead(now)));
    assert_eq!(phase(&app), &Phase::Attaching);

    // None has begun: the program ends, and the daemon says why it knows of none.
    let mut app = talking();
    tell_lead(&mut app, ended());
    app.settle_lead();
    let why = "the conversation with the lead was cleared";
    answer_lead(&mut app, Asked::Show, Err(why));
    let screen = shown(&mut app);
    assert!(screen.contains(why), "{screen}");
    assert!(screen.contains("nook lead --group shop log 1"), "{screen}");
    // The user can go to the last screen, and stays there.
    pauses(&mut app);
    press(&mut app, KeyCode::Char('d'));
    answer_lead(&mut app, Asked::List, Err("no answer"));
    later(&mut app);
    answer_lead(&mut app, Asked::Show, Err(why));
    assert!(shown(&mut app).contains("ready"));
}

/// What the daemon lists of the lead of the group, whose conversations `cleared` are over.
fn listed(cleared: &[u32]) -> Response {
    let status = |of, cleared: &[u32]| LeadStatus {
        of,
        label: "shop".to_owned(),
        reads: Vec::new(),
        state: Some(LeadState::Waiting),
        lead: None,
        plans: Vec::new(),
        cleared: cleared.to_vec(),
        ends: Vec::new(),
        error: None,
    };
    let leads = vec![
        status(of_project("app"), &[1]),
        status(of_group("shop"), cleared),
    ];
    Response::Leads { leads }
}

#[test]
fn a_conversation_that_is_over_is_known_also_without_a_way_to_the_lead() {
    for at in [ended, lost] {
        let mut app = talking();
        tell_lead(&mut app, at());
        let at = at();
        let before = phase(&app).clone();
        later(&mut app);
        answer_lead(&mut app, Asked::Show, Err("there is no conversation"));
        // That of another lead is over, and not this one.
        answer_lead(&mut app, Asked::List, Ok(listed(&[2])));
        assert_eq!(phase(&app), &before, "{at:?}");

        // It is asked again until it is known.
        later(&mut app);
        answer_lead(&mut app, Asked::Show, Err("there is no conversation"));
        answer_lead(&mut app, Asked::List, Ok(listed(&[1])));
        assert_eq!(phase(&app), &Phase::Over(Over::Replaced), "{at:?}");
        assert!(!open_lead(&app).is_lost());
        let screen = in_one_line(&shown(&mut app));
        assert!(screen.contains("a project left the group"), "{screen}");
        assert!(!screen.contains("there is no conversation"), "{screen}");
    }
}

#[test]
fn a_program_that_runs_is_not_looked_for_among_the_conversations_that_are_over() {
    let mut app = talking();
    later(&mut app);
    answer_lead(&mut app, Asked::Show, Err("no answer"));
    assert!(lead_asks(&mut app).is_empty());

    // The way is back before the list comes.
    tell_lead(&mut app, lost());
    app.lead.as_mut().unwrap().is_asking = false;
    later(&mut app);
    answer_lead(&mut app, Asked::Show, Err("no answer"));
    tell_lead(&mut app, resized(20, 80));
    answer_lead(&mut app, Asked::List, Ok(listed(&[1])));
    assert_eq!(phase(&app), &Phase::Typing);
}

#[test]
fn what_the_lead_did_until_it_was_cleared_elsewhere_is_told() {
    let over = || {
        let mut app = talking();
        later(&mut app);
        let now = Lead {
            conversation: 2,
            ..lead_of_projects(&["app"])
        };
        answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now)));
        app
    };
    let mut app = over();
    let asks = app.asks.clone();
    let asked: Vec<Request> = asks.iter().map(request).collect();
    let lead = of_group("shop");
    let conversation = 1;
    assert_eq!(asked, [Request::ListLeadTasks { lead, conversation }]);
    let tasks = vec![made(24, "app", "The last one")];
    let unread = vec!["api: it is\nbroken".to_owned()];
    let got = Response::LeadTasks { tasks, unread };
    answer_lead(&mut app, Asked::Tasks, Ok(got));
    let screen = in_one_line(&shown(&mut app));
    for word in [
        "task 24 for app · The last one",
        "which tasks the lead has made for api: it is broken",
    ] {
        assert!(screen.contains(word), "{word}: {screen}");
    }

    let mut app = over();
    answer_lead(&mut app, Asked::Tasks, Err("the disk is full"));
    let screen = in_one_line(&shown(&mut app));
    let word = "which tasks the lead has made since: the disk is full";
    assert!(screen.contains(word), "{screen}");
}

#[test]
fn a_way_that_stays_lost_is_said_once() {
    let mut app = talking();
    tell_lead(&mut app, lost());
    later(&mut app);
    let now = lead_of_projects(&["app", "api"]);
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now)));
    assert!(open_lead(&app).is_lost());
    app.settle_lead();
    assert!(attached(&mut app).is_some());
    app.bottom = Bottom::Keys;
    tell_lead(&mut app, lost());
    assert_eq!(said(&app), "");
    assert!(shown(&mut app).contains("no way to the lead"));

    // The same before it was there for the first time.
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.asks.clear();
    app.open_lead(of_group("shop"));
    let now = lead_of_projects(&["app", "api"]);
    answer_lead(&mut app, Asked::Start, Ok(Response::Lead(now.clone())));
    app.settle_lead();
    assert!(!open_lead(&app).is_lost());
    tell_lead(&mut app, lost());
    assert_eq!(said(&app), "No way to the lead: the daemon stopped");
    app.bottom = Bottom::Keys;
    later(&mut app);
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now)));
    app.settle_lead();
    tell_lead(&mut app, lost());
    assert_eq!(said(&app), "");
}

#[test]
fn notes_that_were_opened_before_there_was_a_way_stay_and_get_no_keys() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.asks.clear();
    app.open_lead(of_group("shop"));
    let now = lead_of_projects(&["app", "api"]);
    answer_lead(&mut app, Asked::Start, Ok(Response::Lead(now)));
    tell_lead(&mut app, lost());
    press(&mut app, KeyCode::Char('d'));
    tell_lead(&mut app, resized(20, 80));
    assert_eq!(phase(&app), &Phase::Beside);
    assert!(open_lead(&app).shows_notes);
    press(&mut app, KeyCode::Char('i'));
    assert_eq!(phase(&app), &Phase::Typing);
    assert!(!open_lead(&app).shows_notes);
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
    app.press(Press::Do(KeyAction::OtherPart));
    assert_eq!(typed(&mut app), b"");
    assert_eq!(phase(&app), &Phase::Beside);
    assert!(open_lead(&app).shows_notes);
}

#[test]
fn what_an_ended_conversation_has_left_to_say_stays_without_its_project() {
    let gone = |app: &mut App| tell_groups(app, &[]);
    // The answer to the clearing comes after the group is gone.
    let mut app = beside();
    app.asks.clear();
    press(&mut app, KeyCode::Char('c'));
    let asks = app.asks.clone();
    gone(&mut app);
    app.asks = asks;
    answer_lead(
        &mut app,
        Asked::Clear,
        Ok(Response::LeadCleared(cleared(1))),
    );
    assert!(shown(&mut app).contains("Conversation 1 is cleared."));
    gone(&mut app);
    assert!(app.lead.is_some());

    let mut app = talking();
    later(&mut app);
    let now = Lead {
        conversation: 2,
        ..lead_of_projects(&["app"])
    };
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now)));
    gone(&mut app);
    assert!(app.lead.is_some());

    // The program has ended, and nothing else is to be said.
    let mut app = talking();
    tell_lead(&mut app, ended());
    gone(&mut app);
    assert!(app.lead.is_none());
}

#[test]
fn c_clears_the_conversation_and_what_the_daemon_says_then_stays_readable() {
    let mut app = beside();
    app.asks.clear();
    press(&mut app, KeyCode::Char('c'));
    let asked: Vec<Request> = app.asks.iter().map(request).collect();
    assert_eq!(
        asked,
        [Request::ClearLead {
            lead: of_group("shop")
        }]
    );
    // Until the answer, there is no other one, and nobody leaves without having read it.
    press(&mut app, KeyCode::Char('c'));
    press(&mut app, KeyCode::Char('i'));
    app.clock += Duration::from_mins(1);
    app.settle_lead();
    assert_eq!(app.asks.len(), 1);
    press(&mut app, KeyCode::Char('q'));
    assert!(app.lead.is_some());
    assert_eq!(said(&app), "Wait until the conversation is cleared.");
    assert!(shown(&mut app).contains("clearing the conversation…"));
    // The program ends before the answer comes.
    tell_lead(&mut app, ended());

    let gone = ClearedLead {
        said: vec!["A process stayed there.".to_owned()],
        changes: vec![taken_away(1, "app", "src/lib.rs")],
        tasks: vec![
            made(24, "app", "Check the coupon"),
            made(25, "api", "Test it"),
        ],
        ..cleared(1)
    };
    answer_lead(&mut app, Asked::Clear, Ok(Response::LeadCleared(gone)));
    let screen = shown(&mut app);
    for word in [
        "Conversation 1 is cleared.",
        "On the board of shop, v lists it and enter opens it.",
        "i begins a new one",
        "A process stayed there.",
        "src/lib.rs",
        "+ task 24 for app",
        "+ task 25 for api",
    ] {
        assert!(screen.contains(word), "{word}: {screen}");
    }
    assert_eq!(app.to_session.last(), Some(&Command::Close));
    // What comes late does not bring it back.
    tell_lead(&mut app, lost());
    later(&mut app);
    assert!(app.asks.is_empty());
    assert!(matches!(phase(&app), Phase::Over(Over::Cleared(_))));
    press(&mut app, KeyCode::Char('c'));
    assert_eq!(said(&app), "There is nothing to clear.");
    press(&mut app, KeyCode::Char('q'));
    assert!(app.lead.is_none());
    assert_eq!(said(&app), "", "no lead is still there");
}

#[test]
fn what_could_not_be_cleared_goes_on() {
    let mut app = beside();
    app.asks.clear();
    press(&mut app, KeyCode::Char('c'));
    let why = "the conversation was not cleared: its program of an earlier talk is not over, \
               because nobody may end it; end it yourself and try again";
    answer_lead(&mut app, Asked::Clear, Err(why));
    assert_eq!(phase(&app), &Phase::Beside);
    let all = in_one_line(&screen(&mut app, (80, 24)));
    let expected = "did not clear the conversation, or did not say so. The conversation was not";
    assert!(all.contains(expected), "{all}");
    assert!(all.contains("end it yourself and try again"), "{all}");
    press(&mut app, KeyCode::Char('i'));
    assert_eq!(phase(&app), &Phase::Typing);
    let row = shown(&mut app);
    assert!(row.contains("1 note  the conversation was not"), "{row}");

    // The next try decides anew.
    press(&mut app, control('g'));
    press(&mut app, KeyCode::Char('c'));
    assert_eq!(open_lead(&app).not_cleared, None);

    // The project or the group went while it was asked.
    let asks = app.asks.clone();
    tell_groups(&mut app, &[]);
    assert!(app.lead.is_some());
    app.asks = asks;
    answer_lead(&mut app, Asked::Clear, Err("no answer"));
    assert!(app.lead.is_none());
}

/// Only without its conversation can it start again.
#[test]
fn a_lead_that_is_refused_can_be_cleared() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.asks.clear();
    app.open_lead(of_group("shop"));
    let why = "api is gone; clear the conversation to begin a new one without it";
    answer_lead(&mut app, Asked::Start, Err(why));
    let screen = shown(&mut app);
    assert!(screen.contains("i try again"), "{screen}");
    assert!(screen.contains("c clear"), "{screen}");
    press(&mut app, KeyCode::Char('c'));
    answer_lead(
        &mut app,
        Asked::Clear,
        Ok(Response::LeadCleared(cleared(1))),
    );
    assert!(shown(&mut app).contains("Conversation 1 is cleared."));
    press(&mut app, KeyCode::Char('c'));
    assert_eq!(said(&app), "There is nothing to clear.");
}

/// A person can give what clears a conversation a key that the program of the lead knows too.
#[test]
fn a_ctrl_key_that_was_meant_for_the_lead_does_nothing_once_it_is_gone() {
    let mut app = talking();
    let file = Look::Text("[keys.lead]\nclear = \"ctrl+l\"\n".to_owned());
    app.settings_changed(&file, Ok([].into()));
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
    starts.open_lead(of_group("shop"));
    let mut ends = talking();
    tell_lead(&mut ends, ended());
    for (mut app, why) in [
        (
            starts,
            "The lead is not there yet, so it did not get this. esc goes back.",
        ),
        (ends, "The lead is gone, so it did not get this."),
    ] {
        app.settings_changed(&file, Ok([].into()));
        app.event(Event::Key(key));
        assert_eq!(said(&app), why);
        press(&mut app, KeyCode::Char('q'));
        assert!(app.lead.is_some(), "{why}");
    }
}

/// The button is one for what the person types.
#[test]
fn a_click_on_enter_sends_what_was_typed_also_if_two_keys_begin_with_it() {
    let mut app = talking();
    let file = Look::Text("[keys.lead]\nother_part = \"enter x\"\n".to_owned());
    app.settings_changed(&file, Ok([].into()));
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
    let ends: [fn(&mut App); 3] = [
        |app| tell_lead(app, ended()),
        |app| tell_groups(app, &[]),
        |app| {
            later(app);
            let now = Lead {
                conversation: 2,
                ..lead_of_projects(&["app"])
            };
            answer_lead(app, Asked::Show, Ok(Response::Lead(now)));
        },
    ];
    for ends in ends {
        let mut app = talking();
        ends(&mut app);
        let before = app.top();
        // Why the window is gone stays in the last row.
        let expected = if app.lead.is_some() {
            gone.to_owned()
        } else {
            said(&app).to_owned()
        };
        assert_ne!(expected, "");
        app.asks.clear();
        // Each letter comes a while after the one before, and all of them take longer than the
        // pause.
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
    press(&mut app, KeyCode::Char('d'));
    assert!(open_lead(&app).shows_notes);
    let mut app = talking();
    press(&mut app, control('g'));
    press(&mut app, KeyCode::Char('d'));
    assert!(open_lead(&app).shows_notes);
}

#[test]
fn a_lead_that_was_started_again_elsewhere_is_there_again() {
    let mut app = beside();
    tell_lead(&mut app, ended());
    later(&mut app);
    let now = lead_of_projects(&["app", "api"]);
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now)));
    assert_eq!(phase(&app), &Phase::Beside);
    app.settle_lead();
    assert!(attached(&mut app).is_some());
    tell_lead(&mut app, resized(20, 80));
    print_lead(&mut app, "all of it again");
    let screen = shown(&mut app);
    assert!(screen.contains("all of it again"), "{screen}");
    assert!(!screen.contains("ready"), "{screen}");
    assert_eq!(phase(&app), &Phase::Beside);
}

/// The names that `space` lists for `i` and `q`.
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
    let goes_on = "back, and the lead goes on";
    let refused = Over::Refused("no".to_owned());
    let is_cleared = Over::Cleared(Box::new(cleared(1)));
    let cases = [
        (Phase::Beside, "type to the lead", goes_on),
        (Phase::Over(Over::Ended), "start the lead again", "back"),
        (
            Phase::Over(Over::Replaced),
            "go to the next conversation",
            "back",
        ),
        (Phase::Over(refused), "try again", "back"),
        (Phase::Over(is_cleared), "begin a new conversation", "back"),
    ];
    let mut app = beside();
    for (stands, i, q) in cases {
        app.lead.as_mut().unwrap().phase = stands;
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
    assert!(open_lead(&app).is_clearing);

    let mut app = shop_board(Scheme::Plain, SIZE);
    app.asks.clear();
    app.open_lead(of_group("shop"));
    let now = lead_of_projects(&["app", "api"]);
    answer_lead(&mut app, Asked::Start, Ok(Response::Lead(now)));
    tell_lead(&mut app, lost());
    press(&mut app, KeyCode::Char('c'));
    assert_eq!(said(&app), "The lead has not started yet.");
    assert!(!open_lead(&app).is_clearing);
}

/// Who types on right after `i` means the lead, and `c` or `q` in that text is no key.
#[test]
fn what_is_typed_before_the_lead_is_there_does_nothing() {
    let opens = || {
        let mut app = shop_board(Scheme::Plain, SIZE);
        app.asks.clear();
        app.open_lead(of_group("shop"));
        type_keys(&mut app, "do check");
        let expected = "The lead is not there yet, so it did not get this. esc goes back.";
        assert_eq!(said(&app), expected);
        app.event(Event::Paste("q".to_owned()));
        assert!(!open_lead(&app).shows_notes);
        let screen = shown(&mut app);
        assert!(screen.contains("esc back"), "{screen}");
        assert!(!screen.contains("q back"), "{screen}");
        app
    };
    let now = || Ok(Response::Lead(lead_of_projects(&["app", "api"])));

    // It is refused in the middle of the text.
    let mut app = opens();
    answer_lead(&mut app, Asked::Start, Err("the project is stopped"));
    type_keys(&mut app, "coupon q");
    assert!(app.asks.is_empty());
    assert!(!open_lead(&app).is_clearing);
    pauses(&mut app);
    press(&mut app, KeyCode::Char('c'));
    assert!(open_lead(&app).is_clearing);

    // It is there in the middle of the text, and gets the rest of it.
    let mut app = opens();
    answer_lead(&mut app, Asked::Start, now());
    type_keys(&mut app, "cq");
    tell_lead(&mut app, resized(20, 80));
    assert_eq!(typed(&mut app), b"");
    type_keys(&mut app, "cq");
    assert_eq!(typed(&mut app), b"cq");

    // The keys that are no text work at once, and so do those of the help.
    let mut app = opens();
    app.open_help();
    press(&mut app, KeyCode::Char('q'));
    assert!(app.help.is_some() && app.lead.is_some());
    let mut app = opens();
    press(&mut app, KeyCode::Esc);
    assert!(app.lead.is_none());
}

#[test]
fn what_is_pasted_before_the_lead_is_there_is_not_lost_in_silence() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.open_lead(of_group("shop"));
    app.event(Event::Paste("check the coupon".to_owned()));
    let expected = "The lead is not there yet, so it did not get this. esc goes back.";
    assert_eq!(said(&app), expected);
}

#[test]
fn the_help_over_a_lead_that_starts_has_its_keys() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.open_lead(of_group("shop"));
    app.open_help();
    press(&mut app, KeyCode::Char('q'));
    assert!(app.help.is_none() && app.lead.is_some());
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
    assert_eq!(phase(&app), &Phase::Over(Over::Ended));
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
fn how_the_lead_stood_before_it_is_cleared_does_not_count() {
    let mut app = beside();
    later(&mut app);
    let asked = std::mem::take(&mut app.asks);
    press(&mut app, KeyCode::Char('c'));
    assert!(open_lead(&app).is_clearing);
    let screen = shown(&mut app);
    assert!(!screen.contains("i type"), "{screen}");
    assert_eq!(listed_ways(&app)[0], None);
    let now = Lead {
        conversation: 2,
        ..lead_of_projects(&["app"])
    };
    app.asks = asked;
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now)));
    assert_eq!(phase(&app), &Phase::Beside);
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
    tell_groups(&mut app, &[]);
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
fn a_project_that_leaves_the_group_keeps_its_lead_and_one_that_leaves_nook_does_not() {
    let projects = ["app", "api", "website", "docs"];
    // The group has one project less. Its lead and that of the project are still there.
    for of in [of_group("shop"), of_project("api")] {
        let mut app = shop_board(Scheme::Plain, SIZE);
        let lead = lead_of_projects(&["api"]);
        talk_to_lead(&mut app, of.clone(), SIZE, (lead, "ready"));
        tell_projects(&mut app, &projects, &[("shop", "The shop", &["app"])]);
        assert_eq!(open_lead(&app).of, of);
        let title = match &of {
            nook_core::protocol::LeadKey::Group(_) => "the lead of the group The shop",
            nook_core::protocol::LeadKey::Project(_) => "the lead of the project api",
        };
        let screen = shown(&mut app);
        assert!(
            screen.contains(title) && screen.contains("ready"),
            "{screen}"
        );
    }

    let mut app = shop_board(Scheme::Plain, SIZE);
    let lead = lead_of_projects(&["api"]);
    talk_to_lead(&mut app, of_project("api"), SIZE, (lead, "ready"));
    tell_projects(&mut app, &["app", "website", "docs"], &[]);
    assert!(app.lead.is_none());
    assert!(app.to_session.contains(&Command::Close));
}

#[test]
fn the_lead_of_a_group_that_is_gone_is_closed_with_a_word() {
    let mut app = grouped(Scheme::Plain);
    let lead = lead_of_projects(&["app", "api"]);
    talk_to_lead(&mut app, of_group("shop"), SIZE, (lead, "ready"));
    tell_groups(&mut app, &[]);
    assert!(app.lead.is_none());
    let expected = "The group shop is gone, and so the conversation with its lead is closed.";
    assert_eq!(said(&app), expected);
    assert_eq!(app.to_session, [Command::Close]);
}

#[test]
fn another_project_that_leaves_nook_does_not_close_the_conversation() {
    let mut app = grouped(Scheme::Plain);
    app.show(&name("website"));
    let lead = lead_of_projects(&["app", "api"]);
    talk_to_lead(&mut app, of_group("shop"), SIZE, (lead, "ready"));
    let groups: &[(&str, &str, &[&str])] = &[("shop", "shop", &["app", "api"])];
    tell_projects(&mut app, &["app", "api", "docs"], groups);
    assert!(app.lead.is_some());
    assert_eq!(app.to_session, []);
}

#[test]
fn a_task_that_the_lead_makes_while_nobody_looks_is_there_afterwards() {
    let mut app = beside();
    // The user reads the notes.
    press(&mut app, KeyCode::Char('d'));
    later(&mut app);
    let now = Lead {
        tasks: vec![made(24, "app", "Check the coupon only once")],
        ..lead_of_projects(&["app", "api"])
    };
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now.clone())));
    let line = "+ task 24 for app · Check the coupon only once · queued";
    assert!(shown(&mut app).contains(line));
    // It stays after more was said, also after the whole screen was drawn again.
    press(&mut app, KeyCode::Char('i'));
    print_lead(&mut app, "\x1b[2J\x1b[1;1Hsomething else");
    let screen = shown(&mut app);
    assert!(
        screen.contains(line) && screen.contains("something else"),
        "{screen}"
    );

    // The user was on the board then.
    let mut app = shop_board(Scheme::Plain, SIZE);
    talk_to_lead(&mut app, of_group("shop"), SIZE, (now, "something else"));
    assert!(shown(&mut app).contains(line));
}

#[test]
fn what_the_daemon_says_only_once_stays_as_long_as_the_conversation_is_open() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    let first = "The last conversation was too old, so this is a new one.";
    let lead = Lead {
        said: vec![first.to_owned()],
        ..lead_of_projects(&["app", "api"])
    };
    talk_to_lead(&mut app, of_group("shop"), SIZE, (lead.clone(), "ready"));
    later(&mut app);
    let second = "A hook is not trusted.";
    let now = Lead {
        said: vec![second.to_owned()],
        ..lead.clone()
    };
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now.clone())));
    later(&mut app);
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now)));
    assert_eq!(open_lead(&app).said, [first, second]);

    // They are about that conversation, and not about the next one.
    press(&mut app, control('g'));
    app.asks.clear();
    press(&mut app, KeyCode::Char('c'));
    let gone = Response::LeadCleared(cleared(1));
    answer_lead(&mut app, Asked::Clear, Ok(gone));
    press(&mut app, KeyCode::Char('i'));
    let next = Lead {
        conversation: 2,
        ..lead_of_projects(&["app", "api"])
    };
    answer_lead(&mut app, Asked::Start, Ok(Response::Lead(next)));
    assert_eq!(open_lead(&app).said, Vec::<String>::new());
}

/// The person decides about it in another terminal.
#[test]
fn a_plan_is_named_only_as_long_as_it_waits() {
    let mut app = beside();
    let names = |app: &mut App, plans: &[&str]| {
        later(app);
        let now = Lead {
            said: vec!["A hook is not trusted.".to_owned()],
            plans: plans.iter().map(|it| (*it).to_owned()).collect(),
            ..lead_of_projects(&["app", "api"])
        };
        answer_lead(app, Asked::Show, Ok(Response::Lead(now)));
        in_one_line(&shown(app))
    };
    // First in the row beside the terminal, and then in the notes.
    for _ in 0..2 {
        let screen = names(&mut app, &["Plan 1 waits."]);
        assert!(screen.contains("Plan 1 waits."), "{screen}");
        let screen = names(&mut app, &["Plan 2 waits."]);
        assert!(screen.contains("Plan 2 waits."), "{screen}");
        assert!(!screen.contains("Plan 1"), "{screen}");
        let screen = names(&mut app, &[]);
        assert!(!screen.contains("Plan"), "{screen}");
        assert!(screen.contains("A hook is not trusted."), "{screen}");
        press(&mut app, KeyCode::Char('d'));
    }
}

/// Its project can be stopped, and the person can still decide about the plan.
#[test]
fn a_plan_is_settled_also_while_the_lead_cannot_start_again() {
    let mut app = beside();
    let stands = |plans: &[&str]| Lead {
        is_running: false,
        plans: plans.iter().map(|it| (*it).to_owned()).collect(),
        ..lead_of_projects(&["app", "api"])
    };
    tell_lead(&mut app, ended());
    app.asks.clear();
    app.settle_lead();
    let waits = Response::Lead(stands(&["Plan 1 waits."]));
    answer_lead(&mut app, Asked::Show, Ok(waits));
    press(&mut app, KeyCode::Char('i'));
    answer_lead(&mut app, Asked::Start, Err("shop is stopped"));
    let screen = in_one_line(&shown(&mut app));
    assert!(screen.contains("Plan 1 waits."), "{screen}");

    later(&mut app);
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(stands(&[]))));

    let screen = in_one_line(&shown(&mut app));
    assert!(!screen.contains("Plan 1"), "{screen}");
    assert!(screen.contains("Shop is stopped"), "{screen}");
    assert!(matches!(phase(&app), Phase::Over(Over::Refused(_))));
}

#[test]
fn what_comes_from_an_earlier_start_does_not_count() {
    let mut app = talking();
    let before = open_lead(&app).number;
    later(&mut app);
    let (then, _) = lead_asks(&mut app).pop().unwrap();
    tell_lead(&mut app, ended());
    pauses(&mut app);
    press(&mut app, KeyCode::Char('i'));
    app.session(Update {
        number: before,
        what: lost(),
    });
    let got = Err("too late".to_owned());
    app.answered(crate::asker::Answer { then, got });
    assert_eq!(phase(&app), &Phase::Starting);
    let screen = shown(&mut app);
    assert!(
        !screen.contains("too late") && !screen.contains("no way"),
        "{screen}"
    );
}

#[test]
fn a_mark_is_known_only_while_a_daemon_tells_it() {
    let mut app = with_marks(Scheme::Plain);
    let state = |app: &App, of| app.state_of_lead(&of);
    assert_eq!(state(&app, of_group("shop")), Some(LeadState::Answered));
    assert_eq!(state(&app, of_project("app")), Some(LeadState::Waiting));
    assert_eq!(state(&app, of_project("docs")), None);
    app.spaces.by_project_mut(&name("app")).unwrap().link = Link::Lost("gone".to_owned());
    assert_eq!(state(&app, of_project("app")), None);
    assert_eq!(state(&app, of_group("shop")), Some(LeadState::Answered));
    app.spaces.by_project_mut(&name("api")).unwrap().link = Link::Lost("gone".to_owned());
    assert_eq!(state(&app, of_group("shop")), None);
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
    assert_eq!(said(&app), LETTER_HINT);
}
