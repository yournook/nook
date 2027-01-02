use std::time::{Duration, SystemTime};

use nook_protocol::cause::{self, ActionKind};
use nook_protocol::changes::{Change, ChangesSoFar};
use nook_protocol::protocol::{Request, Response, Snapshot};
use nook_protocol::task::{Task, TaskId, TaskState};
use nook_protocol::terminal::TerminalSize;
use nook_protocol::transition::{Trigger, transitions};

use super::{AGAIN_AFTER, Answered, Phase, SessionOutput, control};
use crate::action::Action;
use crate::app::{self, App, Bottom, Link};
use crate::asker::Ask;
use crate::asker::{Then, Want};
use crate::fixtures::*;
use crate::form::Purpose;
use crate::input::Top;
use crate::keys::Press;
use crate::select::Place;
use crate::session::{Command, Update, What};
use crate::theme::Scheme;
use crate::ui::Does;
use nook_client::ui_settings::KeyAction;

use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};

const SIZE: (u16, u16) = (120, 34);

fn interactive(overview: Task) -> Task {
    Task {
        interactive: true,
        ..overview
    }
}

fn board() -> App {
    let running = interactive(task(5, TaskState::Running, "setup finished", 60));
    let failed = task(6, TaskState::Failed, "test: exit code 101", 60);
    let mut app = app(Scheme::Plain, vec![running, failed]);
    render(&mut app, SIZE.0, SIZE.1);
    app
}

fn talk(output: &str) -> App {
    let mut app = board();
    talk_to(&mut app, 5, SIZE, output.as_bytes());
    app
}

fn typed(app: &mut App) -> Vec<u8> {
    let commands = app.to_session.drain(..);
    let bytes = commands.filter_map(|command| match command {
        Command::Type(bytes) => Some(bytes),
        _ => None,
    });
    bytes.flatten().collect()
}

fn is_typing(app: &App) -> bool {
    app.talk.as_ref().unwrap().phase == Phase::Typing
}

fn status(app: &mut App, at: SystemTime) -> String {
    let terminal = render_at(app, at, SIZE);
    let screen = text(terminal.backend().buffer());
    screen.lines().nth(4).unwrap().to_owned()
}

#[test]
fn every_key_reaches_the_agent_but_the_first_ctrl_g() {
    let mut keys: Vec<KeyEvent> = (' '..='~').map(|char| KeyCode::Char(char).into()).collect();
    keys.extend(('a'..='z').filter(|&letter| letter != 'g').map(control));
    keys.extend(
        [
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::Tab,
            KeyCode::BackTab,
            KeyCode::Backspace,
            KeyCode::Delete,
            KeyCode::Insert,
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Home,
            KeyCode::End,
            KeyCode::PageUp,
            KeyCode::PageDown,
        ]
        .map(KeyEvent::from),
    );
    keys.extend((1..=12).map(|number| KeyEvent::from(KeyCode::F(number))));
    let mut app = talk("ready");
    for key in keys {
        for kind in [KeyEventKind::Press, KeyEventKind::Repeat] {
            press(&mut app, KeyEvent { kind, ..key });
            assert!(!typed(&mut app).is_empty(), "{key:?}");
            assert!(is_typing(&app) && !app.leave, "{key:?}");
            assert!(app.form.is_none() && app.menu.is_none(), "{key:?}");
        }
    }

    press(&mut app, control('g'));
    assert_eq!(typed(&mut app), b"");
    assert!(!is_typing(&app));
    press(&mut app, control('g'));
    assert_eq!(typed(&mut app), b"\x07");
    assert!(is_typing(&app));
}

#[test]
fn ctrl_c_goes_to_the_agent_and_asks_to_leave_only_while_not_typing() {
    let mut app = talk("ready");

    press(&mut app, control('c'));
    press(&mut app, control('c'));
    assert_eq!(typed(&mut app), b"\x03\x03");
    assert!(!app.leave);

    press(&mut app, control('g'));
    press(&mut app, control('c'));
    assert!(matches!(app.bottom, Bottom::Leave(_)));
    assert_eq!(typed(&mut app), b"");
}

#[test]
fn the_key_to_stop_typing_is_always_shown_while_typing() {
    for size in [SIZE, (80, 24)] {
        let mut app = board();
        talk_to(&mut app, 5, size, b"ready");
        press(&mut app, control('c'));
        assert!(text(&render(&mut app, size.0, size.1)).contains("ctrl+g Stop typing"));

        press(&mut app, control('g'));
        let shown = text(&render(&mut app, size.0, size.1));
        assert!(
            shown.contains("i Type") && shown.contains("q Back"),
            "{shown}"
        );
    }
}

#[test]
fn a_letter_of_another_script_with_ctrl_is_not_typed() {
    let mut app = talk("ready");

    // What a terminal with exact keys reports for `ctrl+g` on a Russian keyboard.
    press(&mut app, control('п'));

    assert_eq!(typed(&mut app), b"");
    assert!(matches!(&app.bottom, Bottom::Wrong(hint) if hint.contains("English")));
    press(&mut app, KeyCode::Char('п'));
    assert_eq!(typed(&mut app), "п".as_bytes());
}

#[test]
fn a_new_message_makes_a_decided_conversation_undecided() {
    let mut app = talk("ready");
    let later = now() + Duration::from_mins(1);
    assert!(status(&mut app, later).contains("? Undecided"));

    press(&mut app, control('g'));
    press(&mut app, KeyCode::Char('a'));
    assert!(status(&mut app, later).contains("✓ Decided"));

    press(&mut app, KeyCode::Char('q'));
    talk_to(&mut app, 5, SIZE, b"ready");
    press(&mut app, KeyCode::Char('x'));
    assert!(status(&mut app, later).contains("✓ Decided"));

    press(&mut app, KeyCode::Enter);
    assert!(status(&mut app, later).contains("⠋ Working"));
    let quiet = later + Duration::from_secs(2);
    assert!(status(&mut app, quiet).contains("? Undecided"));
}

#[test]
fn the_user_can_take_back_that_it_is_decided_and_another_run_is_not() {
    let mut app = talk("ready");
    let later = now() + Duration::from_mins(1);
    press(&mut app, control('g'));
    press(&mut app, KeyCode::Char('a'));
    press(&mut app, KeyCode::Char('a'));
    assert!(status(&mut app, later).contains("? Undecided"));

    press(&mut app, KeyCode::Char('a'));
    press(&mut app, KeyCode::Char('q'));
    put(
        &mut app,
        interactive(task(5, TaskState::Running, "setup finished", 1)),
    );
    talk_to(&mut app, 5, SIZE, b"ready");
    assert!(status(&mut app, later).contains("? Undecided"));
}

#[test]
fn the_agent_works_from_a_message_until_it_is_quiet() {
    let mut app = talk("ready");
    // So that the mark is the same at every time.
    app.has_motion = false;
    let start = now() + Duration::from_mins(1);
    assert!(status(&mut app, start).contains("? Undecided"));

    // The echo of what is typed is no work.
    press(&mut app, KeyCode::Char('x'));
    let echo = start + Duration::from_millis(250);
    app.clock = echo;
    print(&mut app, "x");
    assert!(status(&mut app, echo).contains("? Undecided"));

    press(&mut app, KeyCode::Enter);
    for second in 1..5 {
        let at = start + Duration::from_secs(second);
        assert!(status(&mut app, at).contains("▸ Working"), "{second}");
        print(&mut app, ".");
    }
    let quiet = start + Duration::from_secs(6);
    assert!(status(&mut app, quiet).contains("? Undecided"));

    print(&mut app, "a job has ended");
    assert!(status(&mut app, quiet).contains("▸ Working"));
}

fn questions(app: &mut App) -> Vec<Option<u64>> {
    let asks = app.asks.drain(..);
    asks.filter_map(|ask| match ask {
        Ask {
            want: Want::Daemon(_, request),
            then: Then::Changes { .. },
        } => {
            let Request::ShowChanges {
                project,
                task,
                known,
            } = *request
            else {
                panic!("{request:?}");
            };
            assert_eq!((project.as_str(), task), ("app", id(5)));
            Some(known)
        }
        _ => None,
    })
    .collect()
}

fn changes(files: u64, lines: u64) -> ChangesSoFar {
    let patch = numbered("+line", lines);
    let file = |number| so_far(&format!("file-{number}"), Change::Added, (lines, 0), &patch);
    ChangesSoFar {
        files: (1..=files).map(file).collect(),
        total: files,
    }
}

fn answer(app: &mut App, answer: Answered) {
    let number = app.talk.as_ref().unwrap().number;
    app.changes_answered(number, answer);
}

fn shown(app: &mut App, size: (u16, u16)) -> String {
    text(&render(app, size.0, size.1))
}

#[test]
fn the_changes_are_asked_for_again_and_again_without_a_key() {
    let mut app = talk("ready");
    let mut at = now() + Duration::from_mins(1);
    status(&mut app, at);
    assert_eq!(questions(&mut app), [None]);
    status(&mut app, at + Duration::from_secs(9));
    assert_eq!(questions(&mut app), [], "one question at a time");
    assert!(shown(&mut app, SIZE).contains("Reading the changes…"));

    let failure = Err("Git has failed".to_owned());
    for (answered, said, title, known) in [
        (
            Ok((1, Some(changes(0, 0)))),
            "nothing changed yet",
            "0 files",
            Some(1),
        ),
        (
            Ok((2, Some(changes(1, 1)))),
            "1 file changed",
            "1 file",
            Some(2),
        ),
        (Ok((3, None)), "1 file changed", "1 file", Some(3)),
        (
            Ok((4, Some(changes(3, 1)))),
            "3 files changed",
            "3 files",
            Some(4),
        ),
        (failure, "", "", Some(4)),
        (
            Ok((6, Some(changes(2, 1)))),
            "2 files changed",
            "2 files",
            Some(6),
        ),
    ] {
        app.clock = at;
        answer(&mut app, answered.clone());
        let row = status(&mut app, at);
        let turn = if said.is_empty() {
            "Your turn  ".to_owned()
        } else {
            format!("Your turn, {said}  ")
        };
        assert!(row.contains(&turn), "{row}");
        assert_eq!(questions(&mut app), [], "{said}: not at once");
        let screen = text(render_at(&mut app, at, SIZE).backend().buffer());
        assert!(
            screen.contains(format!("Changes so far  {title}").trim_end()),
            "{screen}"
        );
        assert_eq!(screen.contains("Git has failed"), answered.is_err());

        at += Duration::from_secs(1);
        status(&mut app, at);
        assert_eq!(questions(&mut app), [known], "{said}");
    }
}

#[test]
fn the_changes_are_asked_for_until_the_gates_have_run_and_stay_there() {
    let mut app = talk("ready");
    answer(&mut app, Ok((1, Some(changes(2, 1)))));
    tell(&mut app, What::Message(Response::SessionEnded));
    put(&mut app, interactive(verifying(5, (2, 4, "lint"), 1)));
    app.asks.clear();
    let later = now() + Duration::from_mins(1);
    status(&mut app, later);
    assert_eq!(questions(&mut app), [Some(1)]);

    put(
        &mut app,
        interactive(task(5, TaskState::Failed, "lint: exit code 1", 1)),
    );
    answer(&mut app, Err("no session runs".to_owned()));
    status(&mut app, later + Duration::from_mins(1));

    assert_eq!(questions(&mut app), []);
    let screen = shown(&mut app, SIZE);
    assert!(
        screen.contains("Changes  2 files") && screen.contains("A file-1  +1"),
        "{screen}"
    );
    assert!(
        !screen.to_lowercase().contains("no session runs"),
        "{screen}"
    );
}

#[test]
fn d_shows_the_changes_in_place_of_the_agent_on_a_narrow_screen() {
    const NARROW: (u16, u16) = (80, 24);
    let mut app = board();
    talk_to(&mut app, 5, NARROW, b"ready");
    answer(&mut app, Ok((1, Some(changes(1, 1)))));
    let screen = shown(&mut app, NARROW);
    assert!(
        screen.contains("ready") && !screen.contains("file-1"),
        "{screen}"
    );

    press(&mut app, KeyCode::Char('d'));
    assert_eq!(typed(&mut app), b"d");
    press(&mut app, control('g'));
    press(&mut app, KeyCode::Char('d'));
    let screen = shown(&mut app, NARROW);
    assert!(
        !screen.contains("ready") && screen.contains("A file-1  +1"),
        "{screen}"
    );
    assert_eq!(app.to_session, [], "the agent keeps its size");
    press(&mut app, KeyCode::Char('d'));
    assert!(shown(&mut app, NARROW).contains("ready"));

    press(&mut app, KeyCode::Char('d'));
    press(&mut app, KeyCode::Char('i'));
    assert!(is_typing(&app));
    assert!(shown(&mut app, NARROW).contains("ready"));
}

#[test]
fn the_keys_and_the_wheel_scroll_the_part_they_belong_to() {
    let mut app = talk("");
    let lines = numbered("printed", 99).replace('\n', "\r\n");
    print(&mut app, lines.trim_end());
    answer(&mut app, Ok((1, Some(changes(1, 99)))));
    let sees = |app: &mut App, terminal: &str, changes: &str| {
        let screen = shown(app, SIZE);
        assert!(
            screen.contains(&format!("{terminal} ")),
            "{terminal}: {screen}"
        );
        assert!(
            screen.contains(&format!("{changes} ")),
            "{changes}: {screen}"
        );
    };
    sees(&mut app, "printed 99", "A file-1  +99");

    press(&mut app, control('g'));
    press(&mut app, KeyCode::Char('G'));
    sees(&mut app, "printed 99", "+line 99");
    press(&mut app, KeyCode::Char('g'));
    press(&mut app, KeyCode::Char('g'));
    sees(&mut app, "printed 99", "A file-1  +99");
    press(
        &mut app,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT),
    );
    sees(&mut app, "printed 99", "A file-1  +99");
    press(&mut app, control('d'));
    sees(&mut app, "printed 99", "+line 30");
    press(&mut app, control('u'));
    press(&mut app, KeyCode::Char('d'));
    press(&mut app, KeyCode::Char('g'));
    sees(&mut app, "printed 1", "A file-1  +99");
    press(&mut app, KeyCode::Char('G'));
    sees(&mut app, "printed 99", "A file-1  +99");

    press(&mut app, KeyCode::Char('i'));
    let area = app.hits.place(&Does::Changes).unwrap();
    let at = (area.x + 2, area.y + 2);
    for _ in 0..9 {
        mouse(&mut app, MouseEventKind::ScrollDown, at);
    }
    sees(&mut app, "printed 99", "+line 40");
    assert!(is_typing(&app));
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), at);
    assert!(!is_typing(&app));
    assert_eq!(typed(&mut app), b"");
    press(&mut app, KeyCode::Char('G'));
    sees(&mut app, "printed 99", "+line 99");
}

#[test]
fn leaving_closes_the_way_to_the_agent_and_going_back_opens_another() {
    let mut app = talk("the first screen");
    let first = app.talk.as_ref().unwrap().number;

    press(&mut app, control('g'));
    press(&mut app, KeyCode::Char('q'));

    assert_eq!(app.to_session, [Command::Close]);
    assert!(app.talk.is_none() && app.details.is_some());
    let said = "The agent of task 5 is still there. i goes on talking.";
    assert_eq!(app.bottom, Bottom::Message(said.to_owned()));

    press(&mut app, KeyCode::Char('i'));
    talk_to(&mut app, 5, SIZE, b"the whole recording");
    let what = What::Message(Response::SessionEnded);
    app.session(Update {
        number: first,
        what,
    });
    assert!(is_typing(&app));
    let shown = text(&render(&mut app, SIZE.0, SIZE.1));
    assert!(shown.contains("the whole recording"));
    assert!(!shown.contains("the first screen"));
}

#[test]
fn the_agent_gets_the_size_of_the_area_where_it_is_drawn() {
    let mut app = talk("ready");
    for size in [(80, 24), (200, 60), (200, 60)] {
        render(&mut app, size.0, size.1);
        let area = app.hits.text(Place::Agent).unwrap();
        let expected = TerminalSize {
            rows: area.height.try_into().unwrap(),
            cols: area.width.try_into().unwrap(),
        };
        let given = std::mem::take(&mut app.to_session);
        let is_new =
            app.talk.as_ref().unwrap().parser.screen().size() != (expected.rows, expected.cols);
        let wanted = is_new.then_some(Command::Resize(expected));
        assert_eq!(given, Vec::from_iter(wanted), "{size:?}");
        tell(&mut app, What::Message(Response::SessionResized(expected)));
    }
    render(&mut app, 3, 2);
    assert_eq!(app.to_session, []);
}

#[test]
fn finishing_asks_the_daemon_once_and_says_why_it_was_refused() {
    let mut app = talk("ready");
    app.asks.clear();
    press(&mut app, control('g'));
    press(&mut app, KeyCode::Char('f'));
    press(&mut app, KeyCode::Char('f'));
    assert_eq!(app.bottom, Bottom::Keys);

    let number = app.talk.as_ref().unwrap().number;
    let asks = std::mem::take(&mut app.asks);
    let [
        Ask {
            want: Want::Daemon(_, request),
            then: Then::Finished { talk },
        },
    ] = &asks[..]
    else {
        panic!("{asks:?}");
    };
    assert_eq!(*talk, number);
    let expected = Request::FinishSession {
        project: "app".parse().unwrap(),
        task: id(5),
        run: Some(1),
    };
    assert_eq!(**request, expected);
    assert!(status(&mut app, now()).contains("⠋ The session ends"));

    app.finish_answered(number, Err("the daemon does not run".to_owned()));
    assert!(matches!(&app.bottom, Bottom::Wrong(why) if why.contains("does not run")));
    press(&mut app, KeyCode::Char('f'));
    assert!(app.asks.iter().any(|ask| matches!(
        ask,
        Ask {
            then: Then::Finished { .. },
            ..
        }
    )));
}

#[test]
fn after_the_agent_has_exited_the_checks_and_the_result_are_shown() {
    let mut app = talk("bye");
    press(&mut app, control('g'));
    tell(&mut app, What::Message(Response::SessionEnded));
    let shown = status(&mut app, now());
    assert!(shown.contains("⠋ The session ends"), "{shown}");
    put(&mut app, interactive(verifying(5, (2, 4, "lint"), 1)));

    let shown = text(&render(&mut app, SIZE.0, SIZE.1));
    assert!(
        shown.contains("⠋ The gates run  Gate 2 of 4: lint"),
        "{shown}"
    );
    assert!(shown.contains("The conversation has ended"), "{shown}");
    assert!(shown.contains("bye"), "what it printed last stays: {shown}");
    press(&mut app, KeyCode::Char('i'));
    assert!(matches!(&app.bottom, Bottom::Wrong(why) if why.contains("has ended")));
    assert_eq!(typed(&mut app), b"");

    let failed = interactive(task(5, TaskState::Failed, "lint: exit code 1", 1));
    put(&mut app, failed.clone());
    give_results(&mut app, results(&failed));
    let shown = text(&render(&mut app, SIZE.0, SIZE.1));
    assert!(shown.contains("✗ Failed  lint: exit code 1"), "{shown}");
    press(&mut app, KeyCode::Char('f'));
    let purpose = app.form.as_ref().map(|form| form.purpose);
    assert_eq!(purpose, Some(Purpose::Act(Action::Fix, id(5))));
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('a'));
    let said = "Task 5 is failed, so it cannot be approved.";
    assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
    press(&mut app, KeyCode::Char('i'));
    assert_eq!(started(&mut app), [id(5)], "another one can follow");
    press(&mut app, KeyCode::Char('q'));
    assert!(app.talk.is_none() && app.details.is_some());
    assert_eq!(app.bottom, Bottom::Keys);
}

#[test]
fn after_the_conversation_the_keys_are_those_of_what_the_core_named() {
    use ActionKind::{MoreTime, Resume};
    for (named, has_resume, name) in [
        (vec![Resume], true, None),
        (vec![MoreTime], false, Some("c Recheck")),
    ] {
        let mut app = talk("bye");
        tell(&mut app, What::Message(Response::SessionEnded));
        let failed = interactive(Task {
            state: TaskState::Failed,
            reason: "test: ran out of time".to_owned(),
            ..with_status(5, github(), 60)
        });
        put(&mut app, failed.clone());
        let mut read = results(&failed);
        with_needs(&failed, &mut read.details);
        let needs_you = read.details.task.needs_you.as_mut().unwrap();
        let first = needs_you.actions[0].clone();
        let actions = named.iter().map(|&kind| cause::Action {
            kind,
            ..first.clone()
        });
        needs_you.actions = actions.collect();
        give_results(&mut app, read);
        let shown = shown(&mut app, (200, 34));
        let mut rows = shown.lines();
        let row = rows.find(|row| row.contains("q Back")).unwrap();
        assert_eq!(row.contains("t Resume"), has_resume, "{shown}");
        match name {
            Some(name) => assert!(row.contains(name), "{shown}"),
            None => assert!(!row.contains("  c "), "{shown}"),
        }
    }
}

#[test]
fn a_lost_connection_is_said_and_takes_no_keys() {
    let mut app = talk("ready");
    tell(&mut app, What::Lost("the daemon does not run".to_owned()));

    assert!(matches!(&app.bottom, Bottom::Wrong(why) if why.contains("does not run")));
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(typed(&mut app), b"");
}

fn opened(app: &mut App) -> usize {
    app.settle_talk();
    let commands = app.to_session.drain(..);
    commands
        .filter(|command| matches!(command, Command::Open { .. }))
        .count()
}

#[test]
fn a_lost_agent_is_attached_again_and_no_key_becomes_one_of_the_ui() {
    let mut app = talk("ready");
    opened(&mut app);
    app.spaces.shown_mut().link = Link::Lost("gone".to_owned());
    tell(&mut app, What::Lost("gone".to_owned()));
    for key in ['q', 'n', ' ', 'D'] {
        press(&mut app, KeyCode::Char(key));
        assert_eq!(typed(&mut app), b"");
        assert!(is_typing(&app) && app.form.is_none() && app.menu.is_none());
        assert!(matches!(&app.bottom, Bottom::Wrong(why) if why.contains("did not get this")));
    }
    let shown = text(&render(&mut app, SIZE.0, SIZE.1));
    assert!(
        shown.contains("No way to the agent, trying again"),
        "{shown}"
    );
    assert!(!shown.contains("has ended"), "{shown}");

    let lost_at = app.clock;
    tell(&mut app, What::Lost("gone".to_owned()));
    app.clock = lost_at + AGAIN_AFTER;
    assert_eq!(opened(&mut app), 0, "the board has no daemon");
    app.spaces.shown_mut().link = Link::Live;
    app.clock = lost_at;
    assert_eq!(opened(&mut app), 0, "it is too early");
    app.clock = lost_at + AGAIN_AFTER;
    assert_eq!(opened(&mut app), 1);
    assert_eq!(opened(&mut app), 0, "one try at a time");
    tell(&mut app, What::Lost("still gone".to_owned()));
    app.clock += AGAIN_AFTER;
    assert_eq!(opened(&mut app), 1);

    let size = Response::SessionResized(TerminalSize::DEFAULT);
    tell(&mut app, What::Message(size));
    let bytes = b"hello".to_vec();
    let output = Response::SessionOutput(SessionOutput { bytes });
    tell(&mut app, What::Message(output));
    let printed = app.talk.as_ref().unwrap().parser.screen().contents();
    assert_eq!(printed.trim(), "hello", "nothing is there twice");
    let shown = text(&render(&mut app, SIZE.0, SIZE.1));
    assert!(!shown.contains("No way to the agent"), "{shown}");
    app.to_session.clear();
    press(&mut app, KeyCode::Char('q'));
    assert_eq!(typed(&mut app), b"q");
}

#[test]
fn what_is_typed_on_after_the_conversation_is_gone_does_nothing() {
    let without_the_task = |app: &mut App| {
        let mut tasks: Vec<_> = app.spaces.shown().live.tasks().cloned().collect();
        tasks.retain(|task| task.id != id(5));
        let snapshot = Snapshot { seq: 9, tasks };
        from_daemon(app, app::Update::Message(Response::Snapshot(snapshot)));
    };
    let ended = |app: &mut App| tell(app, What::Message(Response::SessionEnded));
    let ends_while_lost = |app: &mut App| {
        tell(app, What::Lost("gone".to_owned()));
        let passed = task(5, TaskState::NeedsReview, "all gates passed", 1);
        put(app, passed);
        app.settle_talk();
    };
    let gone = "The agent is gone, so it did not get this.";
    let closed = "The conversation is closed, so the agent did not get this.";
    for (ends, says) in [
        (&without_the_task as &dyn Fn(&mut App), closed),
        (&ended, gone),
        (&ends_while_lost, gone),
    ] {
        let mut app = talk("ready");
        put(
            &mut app,
            task(7, TaskState::NeedsReview, "all gates passed", 1),
        );
        assert_eq!(app.top(), Top::Talk);
        ends(&mut app);
        app.asks.clear();
        // All of the letters take longer than the pause.
        for letter in "a fix, and D\n".chars() {
            app.clock += Duration::from_millis(600);
            type_keys(&mut app, &letter.to_string());
            assert_eq!(app.bottom, Bottom::Wrong(says.to_owned()));
        }
        app.event(Event::Paste("a".to_owned()));
        assert!(app.form.is_none() && app.asks.is_empty());
        app.clock += Duration::from_secs(1);
        press(&mut app, KeyCode::Char('?'));
        assert!(
            app.help.is_some(),
            "after a pause, the keys are those of the UI"
        );
    }

    // Who does not type means the UI at once.
    let mut app = talk("ready");
    press(&mut app, control('g'));
    ended(&mut app);
    press(&mut app, KeyCode::Char('?'));
    assert!(app.help.is_some());
}

/// Returns the size of the area where the agent is drawn, and what was sent to the session.
fn resize(app: &mut App, size: (u16, u16)) -> (TerminalSize, Vec<Command>) {
    app.to_session.clear();
    render(app, size.0, size.1);
    let area = app.hits.text(Place::Agent).unwrap();
    let area = super::size_of(area).unwrap();
    (area, std::mem::take(&mut app.to_session))
}

fn opened_with(commands: &[Command]) -> TerminalSize {
    let [Command::Open { size, .. }] = commands else {
        panic!("{commands:?}");
    };
    *size
}

#[test]
fn a_lost_agent_is_attached_again_after_a_resize_that_it_could_not_get() {
    for finishes in [false, true] {
        let mut app = board();
        app.spaces.shown_mut().select(id(5));
        app.talk_to_current();
        let (first, commands) = resize(&mut app, SIZE);
        assert_eq!(opened_with(&commands), first);
        if finishes {
            tell(&mut app, What::Message(Response::SessionResized(first)));
            press(&mut app, control('g'));
            press(&mut app, KeyCode::Char('f'));
        }
        let (second, commands) = resize(&mut app, (200, 60));
        assert_eq!(commands, [], "finishes: {finishes}");

        tell(&mut app, What::Lost("gone".to_owned()));
        app.clock += AGAIN_AFTER;
        app.settle_talk();

        assert_eq!(opened_with(&app.to_session), second, "finishes: {finishes}");
    }
}

#[test]
fn a_resize_while_a_lost_agent_is_attached_again_reaches_it_afterwards() {
    let mut app = talk("ready");
    tell(&mut app, What::Lost("gone".to_owned()));
    let (_, commands) = resize(&mut app, (200, 60));
    assert_eq!(commands, [], "nobody would get it");
    app.clock += AGAIN_AFTER;
    app.settle_talk();
    let given = opened_with(&app.to_session);

    let (wanted, commands) = resize(&mut app, (100, 30));
    assert_ne!(wanted, given);
    assert_eq!(commands, [], "nobody would get it");
    tell(&mut app, What::Message(Response::SessionResized(given)));
    app.settle_talk();
    app.settle_talk();

    assert_eq!(app.to_session, [Command::Resize(wanted)], "once is enough");
}

#[test]
fn a_conversation_that_ended_while_the_way_was_lost_has_ended() {
    let mut app = talk("ready");
    opened(&mut app);
    tell(&mut app, What::Lost("gone".to_owned()));
    let over = task(5, TaskState::Verifying, "the agent is done", 1);
    put(&mut app, interactive(over));
    app.clock += AGAIN_AFTER;
    assert_eq!(opened(&mut app), 0);
    assert_eq!(app.talk.as_ref().unwrap().phase, Phase::Ended);

    app.press(Press::Do(KeyAction::Open));
    assert_eq!(app.talk.as_ref().unwrap().phase, Phase::Ended);
}

fn started(app: &mut App) -> Vec<TaskId> {
    let asks = app.asks.drain(..);
    let tasks = asks.filter_map(|ask| match ask {
        Ask {
            want: Want::Daemon(_, request),
            then: Then::Started { task, .. },
        } => {
            let project = "app".parse().unwrap();
            let expected = Request::StartConversation {
                project,
                task,
                run: Some(1),
            };
            assert_eq!(*request, expected);
            Some(task)
        }
        _ => None,
    });
    tasks.collect()
}

#[test]
fn a_conversation_starts_about_each_stopped_task_and_about_no_other() {
    for state in states() {
        let stopped = transitions().any(|row| (row.0, row.1) == (Some(state), Trigger::Talk));
        let mut app = app(Scheme::Plain, vec![task(6, TaskState::Running, "", 1)]);
        for size in [SIZE, (80, 24)] {
            render(&mut app, size.0, size.1);
            app.open_details();
            put(&mut app, task(6, state, "why", 60));
            render(&mut app, size.0, size.1);
            let has_button = app.hits.button(KeyCode::Char('i')).is_some();
            assert_eq!(has_button, stopped, "{state} at {size:?}");
        }

        press(&mut app, KeyCode::Char('i'));

        let asked: &[TaskId] = if stopped { &[id(6)] } else { &[] };
        assert_eq!(started(&mut app), asked, "{state}");
        assert_eq!(matches!(app.bottom, Bottom::Wrong(_)), !stopped, "{state}");
        assert!(app.talk.is_none());
    }
}

#[test]
fn a_conversation_can_be_opened_before_its_agent_runs() {
    for state in [
        TaskState::Waiting,
        TaskState::Queued,
        TaskState::Preparing,
        TaskState::Running,
    ] {
        let overview = interactive(task(6, state, "why", 60));
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, SIZE.0, SIZE.1);

        type_keys(&mut app, "it");

        let talk = app.talk.as_ref().map(|talk| talk.task);
        assert_eq!(talk, Some(id(6)), "{state}");
    }
}

#[test]
fn the_conversation_opens_once_the_daemon_has_started_it() {
    let mut app = board();
    app.spaces.shown_mut().select(id(6));
    type_keys(&mut app, "itit");
    assert_eq!(started(&mut app), [id(6)], "once is enough");

    app.answered(answers::started(
        app.spaces.shown().project.clone(),
        id(6),
        Ok(()),
    ));

    assert_eq!(app.talk.as_ref().map(|talk| talk.task), Some(id(6)));
    put(&mut app, interactive(task(6, TaskState::Running, "", 0)));
    render(&mut app, SIZE.0, SIZE.1);
    let opened = app
        .to_session
        .drain(..)
        .any(|command| matches!(command, Command::Open { task, .. } if task == id(6)));
    assert!(opened);
}

#[test]
fn who_starts_a_conversation_on_a_full_disk_is_told_wherever_they_are_then() {
    let short = "the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB";
    let reason = format!("a conversation needs no slot, although {short}");
    for is_elsewhere in [false, true] {
        let mut app = board();
        app.spaces.shown_mut().select(id(6));
        type_keys(&mut app, "it");
        if is_elsewhere {
            app.spaces.shown_mut().select(id(5));
        }
        let project = app.spaces.shown().project.clone();
        app.answered(answers::started_for(project, id(6), Ok(&reason)));

        let says = format!("Task 6 talks with you. But {short}.");
        assert_eq!(app.bottom, Bottom::Message(says));
        assert_eq!(app.talk.is_some(), !is_elsewhere);
        let screen = text(&render(&mut app, SIZE.0, SIZE.1));
        assert!(screen.contains("3.1 GB free"), "{screen}");
    }
}

#[test]
fn a_refused_conversation_says_why_and_can_be_asked_for_again() {
    let mut app = board();
    app.spaces.shown_mut().select(id(6));
    type_keys(&mut app, "it");

    app.answered(answers::started(
        app.spaces.shown().project.clone(),
        id(6),
        Err("add `interactive_args`".to_owned()),
    ));

    assert!(app.talk.is_none());
    let said = "No conversation about task 6: add `interactive_args`";
    assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
    started(&mut app);
    type_keys(&mut app, "it");
    assert_eq!(started(&mut app), [id(6)]);
}

#[test]
fn a_conversation_does_not_open_over_what_the_user_does_meanwhile() {
    let start = |app: &mut App| {
        app.spaces.shown_mut().select(id(6));
        type_keys(app, "it");
    };
    let accept = |app: &mut App| {
        app.answered(answers::started(
            app.spaces.shown().project.clone(),
            id(6),
            Ok(()),
        ));
    };
    let said = "The agent of task 6 waits for you. Choose it to open the conversation.";
    let said = Bottom::Message(said.to_owned());

    let mut app = board();
    start(&mut app);
    app.spaces.shown_mut().select(id(5));
    accept(&mut app);
    assert!(app.talk.is_none());
    assert_eq!(app.bottom, said);

    let mut app = board();
    start(&mut app);
    press(&mut app, KeyCode::Char('n'));
    accept(&mut app);
    assert!(app.talk.is_none() && app.form.is_some());
    assert_eq!(app.later, Some(said.clone()));

    let mut app = board();
    start(&mut app);
    press(&mut app, KeyCode::Char('i'));
    accept(&mut app);
    assert!(app.talk.is_none());
    assert_eq!(app.later, Some(said.clone()));

    let mut app = board();
    start(&mut app);
    type_keys(&mut app, "ip");
    assert!(app.console.is_some());
    accept(&mut app);
    assert!(app.talk.is_none());
    // It is still the chosen one.
    let waits = "The agent of task 6 waits for you. On the board, i t opens the conversation.";
    assert_eq!(app.bottom, Bottom::Message(waits.to_owned()));
    app.spaces.shown_mut().select(id(5));
    app.open_followed(id(5));
    assert!(app.talk.is_none());
    let waits = "The agent of task 5 waits for you. On the board, i t opens the conversation.";
    assert_eq!(app.bottom, Bottom::Message(waits.to_owned()));
}

#[test]
fn a_task_whose_worktree_was_never_ready_has_nothing_to_talk_about() {
    let bare = Task {
        previous_state: Some(TaskState::Preparing),
        ..task(6, TaskState::Error, "setup: exit code 1", 60)
    };
    let mut app = app(Scheme::Plain, vec![bare]);
    render(&mut app, SIZE.0, SIZE.1);

    type_keys(&mut app, "it");

    assert_eq!(started(&mut app), []);
    assert!(matches!(&app.bottom, Bottom::Wrong(why) if why.contains("never ready")));
}

#[test]
fn a_task_without_a_worktree_has_nothing_to_talk_about() {
    for (state, said) in [
        (
            TaskState::Merged,
            "Task 6 was merged, so its worktree is gone.",
        ),
        (
            TaskState::Cleaned,
            "Task 6 is cleaned, so its worktree is gone.",
        ),
        (
            TaskState::Dropped,
            "Task 6 is dropped, so its worktree is gone. t resumes it, T retries it.",
        ),
    ] {
        let closed = Task {
            previous_state: Some(TaskState::Passed),
            ..task(6, state, "PR #38", 60)
        };
        let mut app = app(Scheme::Plain, vec![closed]);
        render(&mut app, SIZE.0, SIZE.1);
        press(&mut app, KeyCode::Char('v'));
        press(&mut app, KeyCode::Enter);

        press(&mut app, KeyCode::Char('i'));

        assert_eq!(started(&mut app), []);
        assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
    }
}

#[test]
fn the_mouse_goes_to_an_agent_that_asked_for_it_and_else_scrolls() {
    let mut app = talk("");
    render(&mut app, SIZE.0, SIZE.1);
    let area = app.hits.text(Place::Agent).unwrap();
    let at = (area.x + 2, area.y + 3);
    let click = MouseEventKind::Down(MouseButton::Left);

    print(&mut app, &"line\r\n".repeat(200));
    mouse(&mut app, MouseEventKind::ScrollUp, at);
    assert_eq!(typed(&mut app), b"");
    assert!(text(&render(&mut app, SIZE.0, SIZE.1)).contains("↓ 3 more"));
    press(&mut app, KeyCode::Char('x'));
    assert!(!text(&render(&mut app, SIZE.0, SIZE.1)).contains("↓ 3 more"));
    typed(&mut app);

    print(&mut app, "\x1b[?1049h");
    mouse(&mut app, MouseEventKind::ScrollDown, at);
    assert_eq!(typed(&mut app), b"\x1b[B\x1b[B\x1b[B");

    print(&mut app, "\x1b[?1000h\x1b[?1006h");
    mouse(&mut app, click, at);
    mouse(&mut app, MouseEventKind::ScrollUp, at);
    assert_eq!(typed(&mut app), b"\x1b[<0;3;4M\x1b[<64;3;4M");

    press(&mut app, control('g'));
    mouse(&mut app, click, at);
    assert_eq!(typed(&mut app), b"");
    assert!(is_typing(&app));
}

#[test]
fn the_buttons_work_while_the_keys_go_to_the_agent() {
    let mut app = talk("ready");
    let click = |app: &mut App, key: KeyEvent| {
        render(app, SIZE.0, SIZE.1);
        let area = app.hits.button(key).unwrap();
        let at = (area.x, area.y);
        mouse(app, MouseEventKind::Down(MouseButton::Left), at);
    };

    click(&mut app, KeyCode::Char('a').into());
    let later = now() + Duration::from_mins(1);
    assert!(status(&mut app, later).contains("✓ Decided"));
    assert!(is_typing(&app));
    click(&mut app, control('g'));
    assert!(!is_typing(&app));
    assert_eq!(typed(&mut app), b"");
}

#[test]
fn the_screen_says_what_ends_and_what_follows() {
    for size in [SIZE, (80, 24)] {
        let mut app = board();
        talk_to(&mut app, 5, size, b"ready");
        let mut seen = Vec::new();
        let mut see = |app: &mut App, wanted: &str| {
            let screen = shown(app, size);
            let is_there = screen.contains(wanted) || screen.to_lowercase().contains(wanted);
            assert!(is_there, "{size:?} {wanted}: {screen}");
            seen.push(screen);
        };
        see(&mut app, " type /exit End talk, run gates ");
        see(&mut app, "keys go to the agent");
        see(&mut app, "Next: the gates");

        press(&mut app, control('g'));
        see(&mut app, " f End talk, run gates   q Back ");
        press(&mut app, KeyCode::Char(' '));
        see(&mut app, " f         End talk, run gates ");
        press(&mut app, KeyCode::Esc);

        press(&mut app, KeyCode::Char('a'));
        let decided = shown(&mut app, size);
        let named = decided.matches(" f End talk, run gates ").count();
        assert_eq!(named, 2, "in the status and in the last row: {decided}");
        press(&mut app, KeyCode::Char('i'));
        see(&mut app, " ctrl+g f End talk, run gates ");

        seen.push(decided);
        for screen in seen {
            assert!(!screen.to_lowercase().contains("finish"), "{screen}");
        }
    }
}

#[test]
fn a_click_on_what_to_type_ends_the_conversation() {
    for size in [SIZE, (80, 24)] {
        let mut app = board();
        talk_to(&mut app, 5, size, b"ready");
        let screen = shown(&mut app, size);
        let mut rows = screen.lines().zip(0..);
        let (before, row) = rows
            .find_map(|(line, row)| Some((line.split_once("/exit")?.0, row)))
            .unwrap();
        let column = u16::try_from(before.chars().count()).unwrap();
        app.asks.clear();

        let click = MouseEventKind::Down(MouseButton::Left);
        mouse(&mut app, click, (column, row));

        let asks = &app.asks;
        assert!(
            matches!(
                asks[..],
                [Ask {
                    then: Then::Finished { .. },
                    ..
                }]
            ),
            "{asks:?}"
        );
        assert_eq!(typed(&mut app), b"");
    }
}

#[test]
fn a_dialog_over_the_conversation_has_the_keys() {
    let mut app = talk("ready");
    press(&mut app, control('g'));
    press(&mut app, KeyCode::Char('s'));
    assert!(app.form.is_some());

    press(&mut app, control('g'));
    press(&mut app, KeyCode::Char('x'));
    app.event(Event::Paste("x".to_owned()));

    assert_eq!(typed(&mut app), b"");
    press(&mut app, KeyCode::Esc);
    assert!(app.form.is_none() && app.talk.is_some());
}

/// The agent sees a line end as `enter` then, so its turn begins.
#[test]
fn a_paste_is_a_message_if_the_agent_does_not_know_pastes_and_it_has_more_than_one_line() {
    for (mode, text, expected) in [
        ("", "one\ntwo", true),
        ("", "one", false),
        ("\x1b[?2004h", "one\ntwo", false),
        ("\x1b[?2004h", "one", false),
    ] {
        let mut parser = super::empty_terminal();
        parser.process(mode.as_bytes());
        let typed = super::typed(&Event::Paste(text.to_owned()), parser.screen());
        let is_message = matches!(typed, super::Typed::Bytes { is_message, .. } if is_message);
        assert_eq!(is_message, expected, "{mode:?} {text:?}");
    }
}

#[test]
fn only_enter_alone_is_a_message() {
    for (code, modifiers, expected) in [
        (KeyCode::Enter, KeyModifiers::NONE, true),
        (KeyCode::Enter, KeyModifiers::SHIFT, false),
        (KeyCode::Char('a'), KeyModifiers::NONE, false),
    ] {
        let event = Event::Key(KeyEvent::new(code, modifiers));
        let typed = super::typed(&event, super::empty_terminal().screen());
        let is_message = matches!(typed, super::Typed::Bytes { is_message, .. } if is_message);
        assert_eq!(is_message, expected, "{event:?}");
    }
}

#[test]
fn only_ctrl_with_c_says_that_it_went_to_the_agent() {
    let c = KeyEvent::from(KeyCode::Char('c'));
    for (key, says) in [(c, false), (control('a'), false), (control('c'), true)] {
        let mut app = talk("ready");
        press(&mut app, key);
        let said = matches!(&app.bottom, Bottom::Message(it) if it.contains("ctrl+c went to"));
        assert_eq!(said, says, "{key:?}");
    }
}
