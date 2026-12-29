use std::collections::BTreeMap;
use std::time::Duration;

use nook_core::protocol::{LeadEnd, LeadKey, LeadState, LeadStatus, Request, Response};
use nook_core::task::TaskState;
use nook_core::ui_settings::Look;
use ratatui::crossterm::event::{KeyCode, MouseEventKind};

use super::{COLUMNS, MOST_BYTES, ROWS, SCROLLBACK, Screened, height};
use crate::app::{App, Bottom, Update};
use crate::asker::{Answer, Ask, Got, Then, Want};
use crate::closed::Chosen;
use crate::fixtures::*;
use crate::golden::{TWO, golden_screens};
use crate::input::LETTER_HINT;
use crate::parts::control;
use crate::theme::Scheme;
use crate::ui::Does;

const SIZE: (u16, u16) = (80, 24);

/// The lead `of` a project or a group, whose conversations are over since so many seconds, if
/// somebody can tell.
fn status(of: LeadKey, label: &str, over: &[(u32, Option<u64>)]) -> LeadStatus {
    let ends = over.iter().filter_map(|&(conversation, since)| {
        Some(LeadEnd {
            conversation,
            ended_at: now() - Duration::from_secs(since?),
        })
    });
    LeadStatus {
        of,
        label: label.to_owned(),
        reads: Vec::new(),
        state: Some(LeadState::Waiting),
        lead: None,
        plans: Vec::new(),
        cleared: over.iter().map(|&(number, _)| number).collect(),
        ends: ends.collect(),
        error: None,
    }
}

/// One that Nook cannot tell anything of.
fn unknown(of: LeadKey, label: &str) -> LeadStatus {
    LeadStatus {
        state: None,
        error: Some("its record is broken".to_owned()),
        ..status(of, label, &[])
    }
}

/// The one thing that the app asked for, which is not asked again.
#[track_caller]
fn asked(app: &mut App) -> Ask {
    let [ask] = std::mem::take(&mut app.asks).try_into().unwrap();
    ask
}

fn answer(app: &mut App, then: Then, got: Result<Got, &str>) {
    let got = got.map_err(str::to_owned);
    app.answered(Answer { then, got });
}

/// Opens the list, for which the daemon has `leads`.
fn list(app: &mut App, leads: Vec<LeadStatus>) {
    app.asks.clear();
    type_keys(app, "v");
    let ask = asked(app);
    assert!(matches!(&ask.want, Want::Daemon(it) if **it == Request::ListLeads));
    answer(app, ask.then, Ok(Got::Response(Response::Leads { leads })));
}

/// The board of `app`, with the tasks 3 and 5 closed 10 and 30 seconds ago.
fn board() -> App {
    let tasks = vec![
        task(1, TaskState::Failed, "why", 5),
        task(3, TaskState::Dropped, "why", 10),
        task(5, TaskState::Dropped, "why", 30),
    ];
    let mut app = projects_app(
        Scheme::Plain,
        &[("app", "app", tasks), ("api", "api", vec![])],
    );
    render(&mut app, SIZE.0, SIZE.1);
    app
}

/// The same with the list open, and one conversation that ended between the two tasks.
fn listed() -> App {
    let mut app = board();
    list(
        &mut app,
        vec![status(of_project("app"), "app", &[(1, Some(20))])],
    );
    app
}

/// The same with the conversation open, in which `log` was printed.
pub(crate) fn reading(log: &[u8]) -> App {
    let mut app = listed();
    type_keys(&mut app, "j\n");
    let ask = asked(&mut app);
    answer(&mut app, ask.then, Ok(Got::LeadLog(Ok(screened(log)))));
    app
}

/// What is in the list from above, with the first row chosen after it.
fn rows(app: &mut App) -> Vec<String> {
    let mut all = Vec::new();
    type_keys(app, "gg");
    loop {
        let chosen = app.closed.as_ref().unwrap().selected.clone();
        let row = match chosen {
            None => return all,
            Some(Chosen::Task(card)) => format!("task {}", card.task),
            Some(Chosen::Talk(of, number)) => format!("{} {number}", of.name()),
        };
        if all.last() == Some(&row) {
            type_keys(app, "gg");
            return all;
        }
        all.push(row);
        type_keys(app, "j");
    }
}

fn screened(log: &[u8]) -> Screened {
    Screened::read(log, Duration::from_secs(60)).unwrap()
}

fn numbered(count: usize) -> Vec<u8> {
    let lines = (1..=count).map(|number| format!("line {number}\r\n"));
    lines.collect::<String>().into_bytes()
}

#[test]
fn without_a_conversation_the_list_has_only_the_tasks() {
    let mut app = board();
    list(&mut app, vec![status(of_project("app"), "app", &[])]);
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("closed  2 tasks "), "{shown}");
    assert!(!shown.contains("conversation"), "{shown}");
    assert_eq!(rows(&mut app), ["task 3", "task 5"]);
}

#[test]
fn a_conversation_stands_where_its_end_is_among_the_tasks() {
    let mut app = listed();
    let shown = screen(&mut app, SIZE);
    assert!(
        shown.contains("closed  2 tasks · 1 conversation "),
        "{shown}"
    );
    let row = shown.lines().find(|row| row.contains('◆')).unwrap();
    assert!(row.contains("conversation 1 · lead of app"), "{row}");
    assert!(row.contains("over") && row.contains("20s"), "{row}");
    assert_eq!(rows(&mut app), ["task 3", "app 1", "task 5"]);
}

#[test]
fn many_conversations_stand_by_their_ends_and_those_without_one_last() {
    let mut app = board();
    let over = [(1, None), (2, None), (4, Some(40)), (7, Some(3))];
    list(&mut app, vec![status(of_project("app"), "app", &over)]);
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("2 tasks · 4 conversations"), "{shown}");
    let wanted = ["app 7", "task 3", "task 5", "app 4", "app 2", "app 1"];
    assert_eq!(rows(&mut app), wanted);
}

#[test]
fn a_list_of_conversations_alone_has_the_first_one_chosen() {
    let mut app = projects_app(Scheme::Plain, &[("app", "app", vec![])]);
    render(&mut app, SIZE.0, SIZE.1);
    app.asks.clear();
    type_keys(&mut app, "v");
    let shown = screen(&mut app, SIZE);
    assert!(
        shown.contains("closed  0 tasks · reading the conversations…"),
        "{shown}"
    );
    assert!(!shown.contains("No task is closed yet."), "{shown}");
    let ask = asked(&mut app);
    let leads = vec![status(of_project("app"), "app", &[(1, Some(20))])];
    answer(
        &mut app,
        ask.then,
        Ok(Got::Response(Response::Leads { leads })),
    );
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("This conversation is over."), "{shown}");
    assert_eq!(app.chosen_talk().unwrap().number, 1);
}

#[test]
fn the_list_is_asked_for_once_and_an_answer_for_an_earlier_one_is_nothing() {
    let mut app = board();
    app.asks.clear();
    type_keys(&mut app, "v");
    let first = asked(&mut app);
    type_keys(&mut app, "qv");
    let second = asked(&mut app);
    for _ in 0..3 {
        screen(&mut app, SIZE);
        type_keys(&mut app, "j");
    }
    assert!(app.asks.is_empty());
    let leads = || vec![status(of_project("app"), "app", &[(1, Some(20))])];
    let got = || Ok(Got::Response(Response::Leads { leads: leads() }));
    answer(&mut app, first.then, got());
    assert_eq!(rows(&mut app), ["task 3", "task 5"]);
    answer(&mut app, second.then, got());
    assert_eq!(rows(&mut app), ["task 3", "app 1", "task 5"]);
}

#[test]
fn a_group_has_the_conversations_of_its_lead_and_of_its_projects() {
    let leads = || {
        vec![
            status(of_group("shop"), "Shop", &[(1, Some(1))]),
            status(of_project("app"), "app", &[(2, Some(2))]),
            status(of_project("api"), "api", &[(3, Some(3))]),
            status(of_project("else"), "else", &[(4, Some(4))]),
        ]
    };
    let none = || [("app", vec![]), ("api", vec![]), ("else", vec![])];
    let mut app = all_in_shop(&none());
    tell_groups(&mut app, &[("shop", "Shop", &["app", "api"])]);
    render(&mut app, SIZE.0, SIZE.1);
    list(&mut app, leads());
    assert_eq!(rows(&mut app), ["shop 1", "app 2", "api 3"]);

    // One of its projects leaves the group while the list is open.
    tell_groups(&mut app, &[("shop", "Shop", &["app"])]);
    assert_eq!(rows(&mut app), ["shop 1", "app 2"]);

    // On the board of a project is only what was said with its own lead.
    type_keys(&mut app, "q");
    app.show_entry(&crate::project_group::Entry::Project(name("api")));
    list(&mut app, leads());
    assert_eq!(rows(&mut app), ["api 3"]);
}

#[test]
fn a_conversation_stays_open_when_its_project_leaves_the_group() {
    let mut app = all_in_shop(&[("app", vec![]), ("api", vec![])]);
    render(&mut app, SIZE.0, SIZE.1);
    list(
        &mut app,
        vec![status(of_project("api"), "api", &[(3, Some(3))])],
    );
    type_keys(&mut app, "\n");
    let ask = asked(&mut app);
    answer(&mut app, ask.then, Ok(Got::LeadLog(Ok(screened(b"kept")))));
    tell_groups(&mut app, &[("shop", "shop", &["app"])]);
    assert!(screen(&mut app, SIZE).contains("kept"));
    type_keys(&mut app, "q");
    assert_eq!(rows(&mut app), [""; 0]);
}

#[test]
fn a_lead_whose_record_is_broken_is_named_and_spoils_no_other() {
    let mut app = all_in_shop(&[("app", vec![]), ("api", vec![]), ("web", vec![])]);
    tell_groups(&mut app, &[("shop", "shop", &["app", "api"])]);
    render(&mut app, SIZE.0, SIZE.1);
    let app_1 = || status(of_project("app"), "app", &[(1, Some(1))]);
    let mut leads = vec![app_1(), unknown(of_project("web"), "web")];
    list(&mut app, leads.clone());
    let shown = screen(&mut app, SIZE);
    assert!(
        !shown.contains("missing"),
        "it is on another board: {shown}"
    );

    type_keys(&mut app, "q");
    leads.push(unknown(of_project("api"), "api"));
    list(&mut app, leads.clone());
    let shown = screen(&mut app, SIZE);
    let why = "The conversations with the lead of api are missing: its record is broken";
    assert!(shown.contains(why), "{shown}");
    assert!(!shown.contains("more)"), "{shown}");
    assert_eq!(rows(&mut app), ["app 1"]);

    type_keys(&mut app, "q");
    leads.push(unknown(of_group("shop"), "shop"));
    list(&mut app, leads);
    assert!(screen(&mut app, SIZE).contains("(+1 more) The conversations"));
}

#[test]
fn a_daemon_that_does_not_answer_leaves_the_tasks_and_says_why() {
    let mut app = board();
    app.asks.clear();
    type_keys(&mut app, "v");
    let ask = asked(&mut app);
    answer(&mut app, ask.then, Err("no answer"));
    let shown = screen(&mut app, SIZE);
    assert!(
        shown.contains("The conversations with leads are missing: no answer"),
        "{shown}"
    );
    assert!(!shown.contains("reading"), "{shown}");
    assert_eq!(rows(&mut app), ["task 3", "task 5"]);
}

#[test]
fn enter_or_a_second_click_opens_a_conversation_and_q_goes_back() {
    let mut app = listed();
    for with_mouse in [false, true] {
        if with_mouse {
            type_keys(&mut app, "gg");
            screen(&mut app, SIZE);
            let on = Does::Kept(of_project("app"), 1);
            let mut places = app.hits.places.iter();
            let area = places.find(|(_, does)| *does == on).unwrap().0;
            click(&mut app, (area.x, area.y));
            assert!(app.kept().is_none(), "the first one chooses it");
            click(&mut app, (area.x, area.y));
        } else {
            type_keys(&mut app, "j\n");
        }
        let ask = asked(&mut app);
        assert!(matches!(&ask.want, Want::LeadLog(of, 1) if *of == of_project("app")));
        assert!(screen(&mut app, SIZE).contains("reading it…"));
        answer(
            &mut app,
            ask.then,
            Ok(Got::LeadLog(Ok(screened(b"What was said")))),
        );
        let shown = screen(&mut app, SIZE);
        assert!(shown.contains("◆  conversation 1 · lead of app"), "{shown}");
        assert!(shown.contains("over for 20s"), "{shown}");
        assert!(shown.contains("What was said"), "{shown}");
        if with_mouse {
            let (_, cross) = app.hits.window();
            click(&mut app, (cross.x, cross.y));
        } else {
            type_keys(&mut app, "q");
        }
        assert!(app.kept().is_none());
        assert_eq!(
            app.chosen_talk().unwrap().number,
            1,
            "the list is still there"
        );
    }
}

#[test]
fn an_answer_for_a_conversation_that_was_left_is_nothing() {
    let mut app = listed();
    type_keys(&mut app, "j\n");
    let first = asked(&mut app);
    type_keys(&mut app, "q\n");
    let second = asked(&mut app);
    answer(
        &mut app,
        first.then,
        Ok(Got::LeadLog(Ok(screened(b"first")))),
    );
    assert!(screen(&mut app, SIZE).contains("reading it…"));
    answer(
        &mut app,
        second.then,
        Ok(Got::LeadLog(Ok(screened(b"second")))),
    );
    assert!(screen(&mut app, SIZE).contains("second"));
}

#[test]
fn a_conversation_that_cannot_be_read_says_why_and_can_be_tried_again() {
    let mut app = listed();
    type_keys(&mut app, "j\n");
    let ask = asked(&mut app);
    answer(
        &mut app,
        ask.then,
        Err("there is no log of the conversation 1"),
    );
    let shown = in_one_line(&screen(&mut app, SIZE));
    let why = "The conversation cannot be read: there is no log of the conversation 1.";
    assert!(shown.contains(why), "{shown}");
    assert!(shown.contains("try again"), "{shown}");
    type_keys(&mut app, "\n");
    let ask = asked(&mut app);
    answer(
        &mut app,
        ask.then,
        Ok(Got::LeadLog(Ok(screened(b"there again")))),
    );
    assert!(screen(&mut app, SIZE).contains("there again"));
    type_keys(&mut app, "\n");
    assert!(app.asks.is_empty(), "it is read");
}

#[test]
fn an_empty_conversation_says_so() {
    let mut app = reading(b"\x1b[2J\r\n");
    assert!(screen(&mut app, SIZE).contains("There was nothing on its screen."));
}

#[test]
fn what_was_read_stays_when_the_daemon_stops() {
    let mut app = reading(b"What was said");
    let number = app.spaces.shown().number;
    app.daemon(number, Update::Lost("it stopped".to_owned()));
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("What was said"), "{shown}");
    type_keys(&mut app, "q");
    assert_eq!(rows(&mut app), ["task 3", "app 1", "task 5"]);
}

#[test]
fn a_long_conversation_scrolls_with_keys_and_the_wheel() {
    let mut app = reading(&numbered(300));
    let has = |app: &mut App, line: &str| screen(app, SIZE).contains(&format!("{line} "));
    assert!(has(&mut app, "line 1") && !has(&mut app, "line 300"));
    type_keys(&mut app, "G");
    assert!(has(&mut app, "line 300") && !has(&mut app, "line 1"));
    type_keys(&mut app, "gg");
    assert!(has(&mut app, "line 1"));
    type_keys(&mut app, "j");
    assert!(!has(&mut app, "line 1") && has(&mut app, "line 2"));
    mouse(&mut app, MouseEventKind::ScrollUp, (40, 12));
    assert!(has(&mut app, "line 1"));
    type_keys(&mut app, "jk");
    assert!(has(&mut app, "line 1"));
    press(&mut app, control('d'));
    assert!(!has(&mut app, "line 1") && has(&mut app, "line 20"));
    press(&mut app, control('u'));
    assert!(has(&mut app, "line 1"));
}

#[test]
fn a_search_goes_through_the_conversation() {
    let mut app = reading(&numbered(300));
    type_keys(&mut app, "/LINE 25\n");
    assert!(screen(&mut app, SIZE).contains("line 25 "));
    type_keys(&mut app, "n");
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("line 250 "), "{shown}");
    assert!(shown.contains("next match"), "{shown}");
    type_keys(&mut app, "N");
    assert!(screen(&mut app, SIZE).contains("line 25 "));
    type_keys(&mut app, "/nowhere\n");
    assert!(
        matches!(&app.bottom, Bottom::Wrong(why) if why == "This conversation does not have it.")
    );

    // The first esc ends the search, and the next one goes back.
    press(&mut app, KeyCode::Esc);
    assert!(!screen(&mut app, SIZE).contains("next match"));
    assert!(app.kept().is_some());
    press(&mut app, KeyCode::Esc);
    assert!(app.kept().is_none() && app.closed.is_some());
}

#[test]
fn nothing_is_searched_before_the_conversation_is_there() {
    let mut app = listed();
    type_keys(&mut app, "j\n/");
    assert!(!matches!(app.bottom, Bottom::Find(_)));
}

#[test]
fn a_search_in_the_list_finds_a_conversation_by_its_row() {
    let mut app = listed();
    type_keys(&mut app, "/Lead of APP\n");
    assert_eq!(app.chosen_talk().unwrap().number, 1);
    type_keys(&mut app, "/nowhere\n");
    let why = "Nothing in this list has \"nowhere\" in it.";
    assert!(
        matches!(&app.bottom, Bottom::Wrong(it) if it == why),
        "{:?}",
        app.bottom
    );
    assert_eq!(app.chosen_talk().unwrap().number, 1);
}

#[test]
fn what_acts_on_tasks_does_nothing_on_a_conversation_and_is_not_offered() {
    let mut app = listed();
    let tasks = screen(&mut app, (160, 40));
    assert!(tasks.contains("enter open"), "{tasks}");
    type_keys(&mut app, "j");
    let shown = screen(&mut app, (160, 40));
    let last = shown.lines().find(|row| row.contains("q close")).unwrap();
    assert!(last.contains("read"), "{last}");
    for other in ["enter open", "retry", "drop", "resume", "clean"] {
        assert!(!last.contains(other), "{other}: {last}");
    }
    for key in "tTdDcCmxXpPrRfuoei".chars() {
        app.bottom = Bottom::Keys;
        app.asks.clear();
        type_keys(&mut app, &key.to_string());
        assert!(app.form.is_none() && app.talk.is_none(), "{key}");
        assert!(app.asks.is_empty(), "{key}: {:?}", app.asks);
        assert!(app.chosen_talk().is_some(), "{key} left the conversation");
        if app.is_covered() {
            press(&mut app, KeyCode::Esc);
        }
    }
    // The list of keys has the one thing that can be done.
    type_keys(&mut app, " ");
    let menu = screen(&mut app, (160, 60));
    assert!(
        menu.contains("conversation 1") && menu.contains("read it"),
        "{menu}"
    );
    assert!(menu.contains("by half of the list"), "{menu}");
}

/// `docs/terminal-ui/keys.md#two-keys-one-after-the-other`
#[test]
fn a_second_key_is_only_for_the_conversation_that_was_chosen_with_the_first() {
    let mut app = listed();
    let file = "[keys.closed]\nopen = \"x y\"\nfind = \"x f\"\nnext_match = \"x n\"\n\
                previous_match = \"x p\"\n";
    app.begin_with_settings(&Look::Text(file.to_owned()), Ok([].into()));
    type_keys(&mut app, "jx");
    let mut other = app.clone();
    app.asks.clear();
    type_keys(&mut app, "y");
    let ask = asked(&mut app);
    // While nothing is read yet, nothing can be found, so the row does not say that it can.
    let row = |app: &mut App| {
        type_keys(app, "x");
        let shown = screen(app, SIZE);
        type_keys(app, "z");
        let names = [
            " y open ",
            " f find ",
            " n next match ",
            " p previous match ",
        ];
        names.map(|name| shown.contains(name))
    };
    assert_eq!(row(&mut app), [true, false, false, false]);
    answer(&mut app, ask.then, Ok(Got::LeadLog(Ok(screened(b"a\r\n")))));
    assert_eq!(row(&mut app), [true, true, false, false]);
    type_keys(&mut app, "xfa\n");
    assert_eq!(row(&mut app), [true, true, true, true]);

    // Another conversation stands in the chosen row now.
    let of_app = Some(Chosen::Talk(of_project("app"), 1));
    let closed = other.closed.as_mut().unwrap();
    assert_eq!(closed.selected, of_app);
    closed.selected = Some(Chosen::Talk(of_project("app"), 2));
    other.asks.clear();
    type_keys(&mut other, "y");
    assert!(other.asks.is_empty() && other.kept().is_none());
}

#[test]
fn a_list_with_nothing_in_it_offers_no_key_to_move() {
    let mut app = projects_app(Scheme::Plain, &[("app", "app", vec![])]);
    render(&mut app, SIZE.0, SIZE.1);
    list(&mut app, vec![status(of_project("app"), "app", &[])]);
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("No task is closed yet."), "{shown}");
    type_keys(&mut app, " ");
    let menu = screen(&mut app, (160, 60));
    assert!(app.is_covered(), "{menu}");
    assert!(!menu.contains("by half of the list"), "{menu}");
}

#[test]
fn nothing_can_be_typed_into_a_conversation() {
    let mut app = reading(b"What was said");
    app.asks.clear();
    type_keys(&mut app, "hello tTdDcCxX\n");
    app.event(ratatui::crossterm::event::Event::Paste("pasted".to_owned()));
    assert!(app.asks.is_empty(), "{:?}", app.asks);
    assert!(app.kept().is_some() && app.form.is_none() && app.talk.is_none());
    assert!(screen(&mut app, SIZE).contains("What was said"));
    // Whoever has another keyboard on is told why nothing happens.
    type_keys(&mut app, "\u{439}");
    assert!(matches!(&app.bottom, Bottom::Wrong(it) if it == LETTER_HINT));
    type_keys(&mut app, "?");
    assert!(app.help.is_some());
}

#[test]
fn a_recording_becomes_the_text_that_was_on_the_screen() {
    let of = |log: &[u8]| screened(log).text;
    assert_eq!(of(b"one\r\n\x1b[31mtwo\x1b[m  \r\n\r\n"), "one\ntwo");
    // What was drawn again is there once.
    assert_eq!(of(b"working 1\r\x1b[Kworking 2\r\x1b[Kdone"), "done");
    // The bytes of a character can be broken, and those of a sequence can be missing.
    assert_eq!(of(b"a\xff\xfeb\x1b["), "ab");
    assert_eq!(of(b""), "");
}

#[test]
fn nothing_that_a_recording_does_to_a_terminal_is_in_the_text() {
    let log = b"a\x1b]52;c;c2VjcmV0\x07b\x1b]0;title\x07c\x1b[6n\x1b[?1000h\x1b[2;5Hd\x07\x1b]8;;https://example.com\x1b\\e";
    let text = screened(log).text;
    assert_eq!(text, "abc\n    de");
    let mut app = reading(log);
    let shown = screen(&mut app, SIZE);
    assert!(!shown.chars().any(|char| char.is_control() && char != '\n'));
}

#[test]
fn what_was_last_on_the_whole_screen_stays() {
    for (enter, leave) in [("1049", "1049"), ("47", "47")] {
        let log = format!("before\r\n\x1b[?{enter}h\x1b[H\x1b[2Jfirst\r\nlast\x1b[?{leave}lafter");
        let text = screened(log.as_bytes()).text;
        let at = |it: &str| text.find(it).unwrap_or_else(|| panic!("{it}: {text}"));
        assert!(
            at("before") < at("first") && at("first") < at("last"),
            "{text}"
        );
        assert!(at("last") < at("after"), "{text}");
    }
    // A program that was killed never left it.
    let text = screened(b"before\r\n\x1b[?1049h\x1b[Hlast").text;
    assert!(text.contains("before") && text.contains("last"), "{text}");
}

#[test]
fn a_very_long_conversation_says_that_its_beginning_is_left_out() {
    // The cursor is in an empty row at the end, so all rows but one are above the screen.
    let most = SCROLLBACK + usize::from(ROWS) - 1;
    let whole = screened(&numbered(most));
    assert!(!whole.is_cut && whole.text.starts_with("line 1\n"));
    let cut = screened(&numbered(most + 1));
    assert!(cut.is_cut && cut.text.starts_with("line 2\n"));
    assert!(cut.text.ends_with(&format!("line {}", most + 1)));

    let mut app = reading(&numbered(most + 1));
    let shown = in_one_line(&screen(&mut app, SIZE));
    let all = "[Nook left out the beginning. In the directory of the project, `nook lead log 1` \
               prints what was on its screen.] line 2 ";
    assert!(shown.contains(all), "{shown}");
    assert!(shown.contains("Its beginning is left out."), "{shown}");
    let mut app = reading(&numbered(most));
    assert!(!screen(&mut app, SIZE).contains("left out"));
}

#[test]
fn only_the_end_of_a_very_large_recording_is_read_and_a_line_without_an_end_stays() {
    let mut log = b"first\r\n".to_vec();
    log.resize(MOST_BYTES - 6, 0);
    log.extend(b"\r\nlast");
    let most = screened(&log[..MOST_BYTES]);
    assert!(!most.is_cut && most.text.starts_with("first"));
    let cut = screened(&[b"a", &log[..MOST_BYTES]].concat());
    assert!(cut.is_cut && !cut.text.contains("first"), "{}", cut.text);

    let endless = screened(&vec![b'x'; usize::from(COLUMNS) * (SCROLLBACK + 200)]);
    assert!(endless.is_cut && endless.text.starts_with("xxx"));
}

#[test]
fn a_recording_that_takes_too_long_is_given_up_and_the_command_is_named() {
    for log in ["text", "\x1b[2J"] {
        let why = Screened::read(log.as_bytes(), Duration::ZERO).unwrap_err();
        assert_eq!(why, "it takes too long to make a text of what is recorded");
    }
    let mut app = listed();
    type_keys(&mut app, "gj\n");
    let ask = asked(&mut app);
    answer(
        &mut app,
        ask.then,
        Ok(Got::LeadLog(Err("it takes too long"))),
    );
    let shown = in_one_line(&screen(&mut app, SIZE));
    let why = "The conversation cannot be read: it takes too long. In the directory of the project, \
               `nook lead log 1` prints what was on its screen.";
    assert!(shown.contains(why), "{shown}");
    assert!(shown.contains(" enter try again "), "{shown}");
    // Without the row of keys, the text above still says how, with the key in use.
    for (keys, says) in [("\"y\"", true), ("[]", false)] {
        let file = format!("[screen]\nhints = false\n[keys.closed]\nopen = {keys}\n");
        app.settings_changed(&Look::Text(file), Ok(BTreeMap::new()));
        app.bottom = Bottom::Keys;
        let shown = in_one_line(&screen(&mut app, SIZE));
        assert_eq!(shown.contains(" y tries again. "), says, "{shown}");
        assert!(!shown.contains("try again"), "{shown}");
        assert_eq!(shown.contains("tries again"), says, "{shown}");
    }
}

#[test]
fn a_recording_that_the_terminal_does_not_get_over_is_no_end_of_the_ui() {
    let log = "\x1b[100;300H\u{2764}\u{fe0f}\x1b[99;299H\u{4e2d}";
    let why = Screened::read(log.as_bytes(), Duration::from_secs(60)).unwrap_err();
    assert_eq!(why, "Nook cannot make sense of what is recorded");
}

#[test]
fn a_conversation_that_ended_last_is_chosen_unless_the_user_has_moved() {
    for (keys, chosen) in [("", "app 1"), ("j", "task 5"), (" ", "task 3")] {
        let mut app = board();
        app.asks.clear();
        type_keys(&mut app, "v");
        let ask = asked(&mut app);
        type_keys(&mut app, keys);
        let leads = vec![status(of_project("app"), "app", &[(1, Some(1))])];
        answer(
            &mut app,
            ask.then,
            Ok(Got::Response(Response::Leads { leads })),
        );
        let is = match app.closed.as_ref().unwrap().selected.clone().unwrap() {
            Chosen::Task(card) => format!("task {}", card.task),
            Chosen::Talk(of, number) => format!("{} {number}", of.name()),
        };
        assert_eq!(is, chosen, "{keys}");
    }
    // The details of a task that is open are still those of the chosen one.
    let mut app = board();
    app.asks.clear();
    type_keys(&mut app, "v\n");
    let ask = app.asks.remove(0);
    let leads = vec![status(of_project("app"), "app", &[(1, Some(1))])];
    answer(
        &mut app,
        ask.then,
        Ok(Got::Response(Response::Leads { leads })),
    );
    assert_eq!(app.closed.as_ref().unwrap().card(), Some(card_of(&app, 3)));
}

#[test]
fn the_height_is_the_last_row_that_the_program_names() {
    for (log, rows) in [
        ("", ROWS),
        ("text 40;1H \x1b[40mred \x1b]40H", ROWS),
        ("\x1b[H\x1b[9;1H", ROWS),
        ("\x1b[10;1H", 10),
        ("\x1b[24;80Hlast\x1b[3;1H", 24),
        ("\x1b[30f", 30),
        ("\x1b[31d", 31),
        ("\x1b[20;40r\x1b[32;1H", 40),
        ("\x1b[300;1H", 300),
        // It asks for the end of the screen, wherever that is.
        ("\x1b[301;1H\x1b[9999;9999H", ROWS),
    ] {
        assert_eq!(height(log.as_bytes()), rows, "{log:?}");
    }
}

#[test]
fn what_scrolls_at_the_last_row_that_the_program_names_stays() {
    let lines = (1..=40).map(|number| format!("\x1b[24;1H\r\nmessage {number}"));
    let text = screened(lines.collect::<String>().as_bytes()).text;
    let wanted: Vec<_> = (1..=40).map(|number| format!("message {number}")).collect();
    assert_eq!(text, wanted.join("\n"));
}

#[test]
fn what_is_erased_stays_unless_the_program_erases_what_is_above_too() {
    let mut log = numbered(60);
    log.extend(b"\x1b[2J\x1b[Hafter");
    let text = screened(&log).text;
    assert!(text.starts_with("line 1\nline 2\n"), "{text}");
    assert!(
        text.contains("line 60\n") && text.ends_with("after"),
        "{text}"
    );

    // It draws everything again, which is there once.
    let mut log = numbered(60);
    log.extend(b"\x1b[2J\x1b[3J\x1b[H");
    log.extend(numbered(60));
    let text = screened(&log).text;
    assert_eq!(text.matches("line 60").count(), 1, "{text}");

    // The cursor stays where it was.
    let text = screened(b"one\r\ntwo\x1b[2Jthree").text;
    assert_eq!(text, "one\ntwo\n\n   three");
    // On the whole screen, only what is there last counts.
    let text = screened(b"\x1b[?1049hfirst\x1b[2J\x1b[Hlast").text;
    assert_eq!(text, "last");
}

#[test]
fn what_a_program_that_was_killed_showed_stays_when_the_lead_goes_on() {
    let again = "\n[nook: the lead starts again]\n";
    for next in ["\x1b[?1049h\x1b[Hsecond\x1b[?1049l", "second"] {
        let log = format!("\x1b[?1049h\x1b[5;9r\x1b[Hfirst{again}{next}");
        let text = screened(log.as_bytes()).text;
        let words: Vec<_> = text.split_whitespace().collect();
        let wanted = "first [nook: the lead starts again] second";
        assert_eq!(words.join(" "), wanted, "{text}");
    }
    // One that enters it again without a word keeps the first one too.
    let text = screened(b"\x1b[?1049hfirst\x1b[?1049h\x1b[Hsecond").text;
    assert_eq!(text, "first\nsecond");
    // The next program is not on the whole screen, which keeps nothing above it.
    let mut log = format!("\x1b[?1049hfirst{again}").into_bytes();
    log.extend(numbered(300));
    let text = screened(&log).text;
    assert!(
        text.contains("first\n") && text.contains("line 1\n"),
        "{text}"
    );
}

#[test]
fn what_was_on_the_whole_screen_is_not_written_into_other_text() {
    let log = b"one\r\ntwo\r\nthree\x1b[1;2H\x1b[?1049h\x1b[Hwhole\x1b[?1049lafter";
    assert_eq!(screened(log).text, "one\ntwo\nthree\nwhole\nafter");
    // Some programs leave it twice.
    let log = b"one\r\n\x1b[?1049h\x1b[Hwhole answer\x1b[?1049l\x1b[?1049lbye";
    assert_eq!(screened(log).text, "one\nwhole answer\nbye");
    // The screen can be full.
    let mut log = numbered(150);
    log.extend(b"end\x1b[?1049h\x1b[Hwhole\x1b[?1049lafter");
    let text = screened(&log).text;
    assert!(text.ends_with("line 150\nend\nwhole\nafter"), "{text}");
}

#[test]
fn the_conversations_have_their_rows_and_a_window() {
    golden_screens(&TWO, |scheme, size| {
        let open = |keys: &str| {
            let mut app = shop_board(scheme, size);
            let leads = vec![
                status(of_group("shop"), "shop", &[(1, Some(9_000)), (2, Some(60))]),
                status(of_project("app"), "app", &[(1, None)]),
            ];
            list(&mut app, leads);
            type_keys(&mut app, keys);
            app
        };
        let mut read = open("gg\n");
        let ask = asked(&mut read);
        let log =
            b"> Which task is next?\r\n\r\n\x1b[1mTask 18\x1b[m has to be looked at first.\r\n";
        answer(&mut read, ask.then, Ok(Got::LeadLog(Ok(screened(log)))));
        vec![("closed-conversations", open("gg")), ("conversation", read)]
    });
}
