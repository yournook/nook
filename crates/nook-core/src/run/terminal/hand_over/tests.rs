use std::time::{Duration, Instant};

use nook_protocol::chat::{TextOutcome, Turn};
use nook_test_support::TempHome;
use tokio::task::yield_now;
use tokio::time::sleep;

use super::plain;
use crate::Error;
use crate::run::talk::fixture::Conversation;
use crate::run::terminal::tests::{Program, open};
use crate::run::terminal::{ENTER_AFTER, Screen, Terminal, TerminalSize, channel};

const LONG: Duration = Duration::from_secs(20);
const PASTED: &[u8] = b"\x1b[200~Go on.\x1b[201~";
/// What erases a field with one short row.
const ERASE: &[u8] = b"\x15\x15\x15\x15\x15\x15\x0b\x0b\x0b\x0b\x0b\x0b";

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

async fn hand(terminal: &Terminal, id: &str, erase: bool) -> TextOutcome {
    terminal
        .hand_over(id.to_owned(), "Go on.", erase)
        .await
        .unwrap()
}

macro_rules! fixture {
    ($terminal:ident, $program:ident, $screen:ident, $conversation:ident) => {
        let dir = TempHome::new();
        let (mut host, $terminal) = channel();
        host.watch.begin_session(false);
        let ($program, mut $screen) = open(&mut host, &dir);
        let $conversation = Conversation::in_terminal(&$terminal);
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

    conversation.talk.sent(std::time::SystemTime::UNIX_EPOCH);
    let outcome = with(&mut screen, hand(&terminal, "1", false)).await;
    assert_eq!(outcome, TextOutcome::Unclear);
    conversation.talk.closed_menu();

    for command in ["/clear", " !ls"] {
        let outcome = terminal.hand_over("2".to_owned(), command, false);
        let outcome = with(&mut screen, outcome).await.unwrap();
        assert_eq!(outcome, TextOutcome::Command);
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
    assert!(with(&mut screen, terminal.break_off()).await);
    with(&mut screen, gets(&program, b"\x1b")).await;
    conversation.ends_turn(true);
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
    assert!(!with(&mut screen, terminal.break_off()).await);
    assert!(!program.has_input());
}

/// The enter would say yes to it.
#[tokio::test(start_paused = true)]
async fn a_text_never_answers_a_question_that_came_while_it_was_typed() {
    fixture!(terminal, program, screen, conversation);
    conversation.is_prompted("Wait.");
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
    let none = terminal.hand_over("1".to_owned(), "Go on.", false).await;
    assert!(matches!(none, Err(Error::NoChat)));
    let _conversation = Conversation::in_terminal(&terminal);
    let long = "x".repeat(100_001);
    for (text, why) in [
        (" \n", "there is no text"),
        (&long[..], "put it into a file"),
    ] {
        let error = terminal.hand_over("1".to_owned(), text, false).await;
        assert!(error.unwrap_err().to_string().contains(why));
    }
}

#[test]
fn a_text_presses_no_key() {
    assert_eq!(
        plain(" a\r\nb\rc\td\x1b[201~\x03\u{9b} \n"),
        "a\nb\nc\td[201~"
    );
}
