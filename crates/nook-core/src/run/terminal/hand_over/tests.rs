use std::time::{Duration, Instant, SystemTime};

use nook_protocol::chat::{TextOutcome, Turn};
use nook_test_support::TempHome;
use tokio::task::yield_now;
use tokio::time::sleep;

use super::plain;
use crate::Error;
use crate::run::talk::fixture::Conversation;
use crate::run::terminal::tests::{Program, open};
use crate::run::terminal::{
    BREAKS_WITHIN, ENTER_AFTER, LOOK_AGAIN, Screen, Terminal, TerminalSize, channel,
};

const LONG: Duration = Duration::from_secs(20);
const PASTED: &[u8] = b"\x1b[200~Go on.\x1b[201~";
/// What erases a field with one short row.
const ERASE: &[u8] = b"\x15\x15\x15\x15\x15\x15\x0b\x0b\x0b\x0b\x0b\x0b";
/// What Claude Code draws, see section 1.14 of docs/agent-behavior.md. The title comes first.
const RESTS: &str = "\x1b]0;✳ Count\x07";
const WORKS: &str = "\x1b]0;◐ Count\x07";
const FIELD: &str = "\x1b[2J\x1b[H────\r\n❯ \r\n────\r\n";
const DIALOG: &str = "\x1b[2J\x1b[H────\r\n Bash command\r\n ❯ 1. Yes\r\n";

/// Lets the terminal work until `done` is.
async fn with<T>(screen: &mut Screen<'_>, done: impl Future<Output = T>) -> T {
    tokio::select! {
        biased;
        done = done => done,
        never = screen.forever() => match never {},
    }
}

/// Reads what is typed next, at once. The clock of the test stands still meanwhile.
async fn gets(program: &Program, expected: &[u8]) {
    let mut got = Vec::new();
    let since = Instant::now();
    while got.len() < expected.len() {
        while !program.has_input() {
            assert!(
                since.elapsed() < LONG,
                "only {:?}",
                got.escape_ascii().to_string()
            );
            yield_now().await;
        }
        got.extend(program.read_some());
    }
    assert_eq!(
        got.escape_ascii().to_string(),
        expected.escape_ascii().to_string()
    );
}

async fn gets_enter(program: &Program) {
    sleep(ENTER_AFTER * 2).await;
    gets(program, b"\r").await;
}

/// Returns once the terminal has seen it. The clock of the test stands still meanwhile.
async fn shows(program: &Program, terminal: &Terminal, parts: &[&str]) {
    let shown = parts.concat();
    let until = terminal.recorded.borrow().len;
    program.print(shown.as_bytes());
    let since = Instant::now();
    loop {
        // One message has at least as many bytes as what it is about.
        if terminal.recorded.borrow().len >= until + shown.len() as u64 {
            return;
        }
        assert!(since.elapsed() < LONG, "the terminal has not seen it");
        yield_now().await;
    }
}

async fn hand(terminal: &Terminal, id: &str, erase: bool) -> TextOutcome {
    hand_text(terminal, id, "Go on.", erase).await
}

async fn hand_text(terminal: &Terminal, id: &str, text: &str, erase: bool) -> TextOutcome {
    let handed = terminal.hand_over(&terminal.recording, id.to_owned(), text, erase);
    handed.await.unwrap()
}

macro_rules! fixture {
    ($terminal:ident, $program:ident, $screen:ident, $conversation:ident) => {
        let dir = TempHome::new();
        let (mut host, $terminal) = channel();
        host.watch.begin_session(false);
        let ($program, mut $screen) = open(&mut host, &dir);
        let $conversation = Conversation::in_terminal(&$terminal);
        with(&mut $screen, shows(&$program, &$terminal, &[RESTS, FIELD])).await;
    };
}

#[tokio::test(start_paused = true)]
async fn a_text_was_taken_once_the_agent_says_that_it_got_it() {
    fixture!(terminal, program, screen, conversation);
    let agent = async {
        gets(&program, PASTED).await;
        assert!(!terminal.chat_now().has_unsent_text);
        gets_enter(&program).await;
        conversation.is_prompted("Something else, and then Go\n on.");
    };
    let both = async { tokio::join!(hand(&terminal, "1", false), agent) };
    assert_eq!(with(&mut screen, both).await.0, TextOutcome::Taken);
}

#[tokio::test(start_paused = true)]
async fn a_text_that_the_agent_does_not_tell_of_was_not_taken() {
    fixture!(terminal, program, screen, conversation);
    conversation.is_prompted("Go on.");
    with(&mut screen, shows(&program, &terminal, &[WORKS])).await;
    let agent = async {
        gets(&program, PASTED).await;
        gets_enter(&program).await;
        conversation.is_prompted("Go");
    };
    let both = async { tokio::join!(hand(&terminal, "1", false), agent) };
    assert_eq!(with(&mut screen, both).await.0, TextOutcome::NotTaken);
    // Nobody knows where it is, so the same again does not send it twice.
    let again = with(&mut screen, hand(&terminal, "1", false)).await;
    assert_eq!((again, program.has_input()), (TextOutcome::NotTaken, false));
}

/// A client whose connection broke asks again.
#[tokio::test(start_paused = true)]
async fn the_same_text_is_typed_once() {
    fixture!(terminal, program, screen, conversation);
    let agent = async {
        gets(&program, PASTED).await;
        gets_enter(&program).await;
        conversation.is_prompted("Go on.");
    };
    let all = async {
        tokio::join!(
            hand(&terminal, "1", false),
            hand(&terminal, "1", false),
            agent
        )
    };
    let (one, other, ()) = with(&mut screen, all).await;
    assert_eq!([one, other], [TextOutcome::Taken; 2]);
    let again = with(&mut screen, hand(&terminal, "1", false)).await;
    assert_eq!((again, program.has_input()), (TextOutcome::Taken, false));
}

#[tokio::test(start_paused = true)]
async fn nothing_is_typed_where_the_text_could_do_something_else() {
    fixture!(terminal, program, screen, conversation);
    let asks = conversation.asks("make");
    let outcome = with(&mut screen, hand(&terminal, "1", false)).await;
    assert_eq!(outcome, TextOutcome::Asks);
    drop(asks);

    // It may have been a command that opens a menu, and the agent shows that a moment later.
    conversation.talk.sent(SystemTime::now());
    let outcome = with(&mut screen, hand(&terminal, "1", false)).await;
    assert_eq!(outcome, TextOutcome::Unclear);
    conversation.talk.closed_menu();

    for command in ["/clear", " !ls", "\x07 /clear", "exit", " quit\n"] {
        let outcome = with(&mut screen, hand_text(&terminal, "2", command, false)).await;
        assert_eq!(outcome, TextOutcome::Command, "{command:?}");
    }
    assert!(!program.has_input());

    // It was refused, so the same one can be sent now.
    let agent = async {
        gets(&program, PASTED).await;
        gets_enter(&program).await;
        conversation.is_prompted("Go on.");
    };
    let both = async { tokio::join!(hand(&terminal, "1", false), agent) };
    assert_eq!(with(&mut screen, both).await.0, TextOutcome::Taken);
}

#[tokio::test(start_paused = true)]
async fn an_unsent_text_of_somebody_else_stays_unless_the_person_erases_it() {
    fixture!(terminal, program, screen, conversation);
    let client = terminal.attach(TerminalSize::DEFAULT);
    client.keyboard.send(b"yes".to_vec()).await;
    with(&mut screen, gets(&program, b"yes")).await;
    assert!(terminal.chat_now().has_unsent_text);
    let outcome = with(&mut screen, hand(&terminal, "1", false)).await;
    assert_eq!((outcome, program.has_input()), (TextOutcome::Unsent, false));

    let agent = async {
        gets(&program, &[ERASE, PASTED].concat()).await;
        gets_enter(&program).await;
        conversation.is_prompted("Go on.");
    };
    let both = async { tokio::join!(hand(&terminal, "1", true), agent) };
    assert_eq!(with(&mut screen, both).await.0, TextOutcome::Taken);
}

#[tokio::test(start_paused = true)]
async fn what_the_agent_put_back_after_a_break_is_erased() {
    fixture!(terminal, program, screen, conversation);
    conversation.is_prompted("Wait.");
    let agent = async {
        gets(&program, b"\x1b").await;
        conversation.ends_turn(true);
    };
    let both = async { tokio::join!(terminal.break_off(&terminal.recording), agent) };
    assert!(with(&mut screen, both).await.0);
    assert!(!program.has_input());
    assert!(!terminal.chat_now().has_unsent_text);
    let agent = async {
        gets(&program, &[ERASE, PASTED].concat()).await;
        gets_enter(&program).await;
        conversation.is_prompted("Go on.");
    };
    let both = async { tokio::join!(hand(&terminal, "1", false), agent) };
    assert_eq!(with(&mut screen, both).await.0, TextOutcome::Taken);

    // Esc would do something else now.
    conversation.ends_turn(false);
    assert!(!with(&mut screen, terminal.break_off(&terminal.recording)).await);
    assert!(!program.has_input());
}

#[tokio::test(start_paused = true)]
async fn a_second_key_breaks_off_an_agent_with_the_keys_of_vim() {
    fixture!(terminal, program, screen, conversation);
    conversation.is_prompted("Wait.");
    let agent = async {
        gets(&program, b"\x1b").await;
        sleep(BREAKS_WITHIN).await;
        gets(&program, b"\x1b").await;
        conversation.ends_turn(true);
    };
    let both = async { tokio::join!(terminal.break_off(&terminal.recording), agent) };
    assert!(with(&mut screen, both).await.0);

    // It would refuse a question that came meanwhile.
    conversation.is_prompted("Wait.");
    let agent = async {
        gets(&program, b"\x1b").await;
        conversation.asks("make")
    };
    let both = async { tokio::join!(terminal.break_off(&terminal.recording), agent) };
    let _asks = with(&mut screen, both).await.1;
    assert!(!program.has_input());
}

/// A dialog can be there without any hook that tells of it.
#[tokio::test(start_paused = true)]
async fn nothing_is_typed_unless_the_terminal_shows_where_it_goes() {
    fixture!(terminal, program, screen, conversation);
    conversation.is_prompted("Wait.");
    let soon = Duration::from_secs(1);
    for (shown, grows_old) in [
        // The title changes before the dialog is there.
        (&[RESTS, FIELD][..], Duration::ZERO),
        (&[WORKS, DIALOG], Duration::ZERO),
        // An agent that works turns the mark in its title.
        (&[WORKS, FIELD], soon * 3),
    ] {
        with(&mut screen, shows(&program, &terminal, shown)).await;
        with(&mut screen, sleep(grows_old)).await;
        let outcome = with(&mut screen, hand(&terminal, "1", false)).await;
        assert_eq!(outcome, TextOutcome::Unclear, "{shown:?}");
        assert!(!program.has_input(), "{shown:?}");
    }

    // The same between two turns, and as soon as it shows the field again.
    conversation.ends_turn(false);
    with(&mut screen, shows(&program, &terminal, &[RESTS, DIALOG])).await;
    let agent = async {
        sleep(soon).await;
        assert!(!program.has_input());
        shows(&program, &terminal, &[FIELD]).await;
        sleep(LOOK_AGAIN).await;
        gets(&program, PASTED).await;
        gets_enter(&program).await;
        conversation.is_prompted("Go on.");
    };
    let both = async { tokio::join!(hand(&terminal, "1", false), agent) };
    assert_eq!(with(&mut screen, both).await.0, TextOutcome::Taken);
}

#[tokio::test(start_paused = true)]
async fn an_agent_that_works_gets_a_text_too() {
    fixture!(terminal, program, screen, conversation);
    // It took the second one into the turn that is over, which nook does not know.
    for prompt in ["Wait.", "And then?"] {
        conversation.is_prompted(prompt);
    }
    with(&mut screen, shows(&program, &terminal, &[WORKS])).await;
    for title in [WORKS, RESTS] {
        let agent = async {
            gets(&program, PASTED).await;
            gets_enter(&program).await;
            conversation.is_prompted("Go on.");
        };
        let both = async { tokio::join!(hand(&terminal, title, false), agent) };
        assert_eq!(with(&mut screen, both).await.0, TextOutcome::Taken);
        conversation.ends_turn(false);
        with(&mut screen, shows(&program, &terminal, &[RESTS])).await;
    }
}

/// The 50 ms before the enter are long enough for a dialog.
#[tokio::test(start_paused = true)]
async fn a_dialog_that_opens_after_the_text_gets_no_enter() {
    for title in [RESTS, WORKS] {
        fixture!(terminal, program, screen, conversation);
        conversation.is_prompted("Wait.");
        with(&mut screen, shows(&program, &terminal, &[WORKS])).await;
        let agent = async {
            // It has not read the text yet, so the enter has not begun to wait.
            program.is_written().await;
            shows(&program, &terminal, &[title, DIALOG]).await;
            gets(&program, PASTED).await;
        };
        let both = async { tokio::join!(hand(&terminal, "1", false), agent) };
        let outcome = with(&mut screen, both).await.0;
        assert_eq!(
            (outcome, program.has_input()),
            (TextOutcome::NotTaken, false)
        );
        assert!(terminal.chat_now().has_unsent_text);
    }
}

#[tokio::test(start_paused = true)]
async fn a_break_drops_a_text_that_waits_for_the_field() {
    fixture!(terminal, program, screen, _conversation);
    with(&mut screen, shows(&program, &terminal, &[DIALOG])).await;
    let client = terminal.attach(TerminalSize::DEFAULT);
    let person = async {
        sleep(Duration::from_secs(1)).await;
        client.keyboard.send(b"\x1b".to_vec()).await;
        gets(&program, b"\x1b").await;
        shows(&program, &terminal, &[FIELD]).await;
    };
    let both = async { tokio::join!(hand(&terminal, "1", false), person) };
    let outcome = with(&mut screen, both).await.0;
    with(&mut screen, sleep(Duration::from_secs(9))).await;
    assert_eq!(
        (outcome, program.has_input()),
        (TextOutcome::Unclear, false)
    );
}

#[tokio::test(start_paused = true)]
async fn a_key_beside_a_report_of_the_focus_goes_to_the_question() {
    fixture!(terminal, program, screen, conversation);
    let _asks = conversation.asks("make");
    let client = terminal.attach(TerminalSize::DEFAULT);
    for (sent, can_answer) in [(&b"\x1b[I"[..], true), (b"\x1b[I\r", false)] {
        client.keyboard.send(sent.to_vec()).await;
        with(&mut screen, gets(&program, sent)).await;
        let Turn::Asks(asked) = terminal.chat_now().turn else {
            panic!("it asks nothing");
        };
        assert_eq!(asked.can_answer, can_answer, "{sent:?}");
    }
}

/// It can have the text already, from the one before it.
#[tokio::test(start_paused = true)]
async fn a_text_for_another_program_of_the_agent_is_refused() {
    fixture!(terminal, program, screen, _conversation);
    let handed = terminal.hand_over("another", "1".to_owned(), "Go on.", false);
    let outcome = with(&mut screen, handed).await.unwrap();
    assert_eq!(
        (outcome, program.has_input()),
        (TextOutcome::OtherProgram, false)
    );
}

#[tokio::test(start_paused = true)]
async fn an_agent_that_rests_is_not_broken_off() {
    fixture!(terminal, program, screen, conversation);
    for prompt in ["Wait.", "And then?"] {
        conversation.is_prompted(prompt);
    }
    conversation.ends_turn(false);
    // It took both into that turn. Two times Esc would open a menu now.
    assert!(with(&mut screen, terminal.break_off(&terminal.recording)).await);
    assert!(!program.has_input());

    with(&mut screen, shows(&program, &terminal, &[WORKS])).await;
    assert!(!with(&mut screen, terminal.break_off("another program")).await);
    assert!(!program.has_input());
    let agent = async {
        gets(&program, b"\x1b").await;
        conversation.ends_turn(true);
    };
    let both = async { tokio::join!(terminal.break_off(&terminal.recording), agent) };
    assert!(with(&mut screen, both).await.0);
}

/// The enter would say yes to it.
#[tokio::test(start_paused = true)]
async fn a_text_never_answers_a_question_that_came_while_it_was_typed() {
    fixture!(terminal, program, screen, conversation);
    conversation.is_prompted("Wait.");
    with(&mut screen, shows(&program, &terminal, &[WORKS])).await;
    let agent = async {
        gets(&program, PASTED).await;
        let asks = conversation.asks("rm -r .");
        sleep(Duration::from_secs(9)).await;
        asks
    };
    let both = async { tokio::join!(hand(&terminal, "1", false), agent) };
    let (outcome, asks) = with(&mut screen, both).await;
    assert_eq!(
        (outcome, program.has_input()),
        (TextOutcome::NotTaken, false)
    );
    let now = terminal.chat_now();
    assert!(now.has_unsent_text && matches!(now.turn, Turn::Asks(_)));
    drop(asks);
}

#[tokio::test(start_paused = true)]
async fn what_is_no_text_is_an_error() {
    let (_host, terminal) = channel();
    let own = &*terminal.recording;
    let none = terminal.hand_over(own, "1".to_owned(), "Go on.", false);
    let none = none.await;
    assert!(matches!(none, Err(Error::NoChat)));
    let _conversation = Conversation::in_terminal(&terminal);
    let long = "x".repeat(100_001);
    for (text, why) in [
        (" \n", "there is no text"),
        (&long[..], "put it into a file"),
    ] {
        let error = terminal.hand_over(own, "1".to_owned(), text, false).await;
        assert!(error.unwrap_err().to_string().contains(why));
    }
}

#[test]
fn a_text_presses_no_key() {
    assert_eq!(
        plain("\x07 a\r\nb\rc\td\x1b[201~\x03\u{9b} \n"),
        "a\nb\nc\td[201~"
    );
}
