use tokio::time::advance;

use super::super::fixture::{ENDS, Played};
use super::*;
use crate::activity::Session;

const SESSION: &str = "0a218508-f669-482b-ad25-ea58910aeb76";
const OTHER: &str = "1b329619-0770-493c-be36-fb69021bfc87";

fn asks(operation: Operation) -> Said {
    let call = None;
    Said::Asks { call, operation }
}

fn runs(command: &str) -> Operation {
    let command = command.to_owned();
    Operation::Command { command }
}

fn ended() -> Said {
    let end = nook_agent::OperationEnd::Succeeded;
    let call = "1".to_owned();
    Said::Ended { call, end }
}

/// The notification for a permission, and any other one.
const QUESTION: Said = Said::Notifies { needs_answer: true };
const NOTICE: Said = Said::Notifies {
    needs_answer: false,
};

/// The question of Claude Code with several answers to choose from.
fn choice() -> Said {
    asks(Operation::Other {
        name: "AskUserQuestion".to_owned(),
        input: serde_json::Value::Null,
    })
}

/// What can happen to a program.
#[derive(Debug)]
enum Then {
    Hears(Said),
    /// A client sends this in one go.
    Types(&'static str),
    /// Its screen moves.
    Prints,
    /// So many seconds pass while the machine does not sleep.
    Passes(u64),
    /// The machine has slept for a day.
    Wakes,
}

/// Whether Nook may end a program, which only its hook and the time decide. Each line has what
/// happens, and what holds then.
#[tokio::test(start_paused = true)]
async fn a_program_in_a_turn_goes_on_until_its_hook_says_the_end_or_nothing_happens_for_an_hour() {
    use InTurn::{No, Unclear, Yes};
    use Then::{Hears, Passes, Prints, Types, Wakes};
    let prompted = || Hears(Said::Prompted);
    let table = [
        // Whatever comes only in a turn begins one, also without a message.
        (vec![Hears(Said::Started)], No),
        (vec![prompted()], Yes),
        (vec![Hears(asks(runs("ls")))], Yes),
        (vec![Hears(ended())], Yes),
        (vec![Hears(QUESTION)], Yes),
        (vec![Hears(NOTICE)], No),
        // Only its end ends it.
        (vec![prompted(), Hears(ENDS)], No),
        (vec![prompted(), Hears(Said::Started)], Yes),
        (vec![prompted(), Hears(NOTICE)], Yes),
        (vec![prompted(), Hears(ENDS), Hears(asks(runs("ls")))], Yes),
        // The end can be missed. Also a question is not over before the hour.
        (vec![prompted(), Passes(3599)], Yes),
        (vec![prompted(), Passes(3600)], Unclear),
        (vec![prompted(), Hears(QUESTION), Passes(3599)], Yes),
        (vec![prompted(), Hears(QUESTION), Passes(3600)], Unclear),
        (vec![prompted(), Hears(choice()), Passes(3599)], Yes),
        (vec![prompted(), Hears(ENDS), Passes(3600)], No),
        // A hook, the screen, and a key each begin the hour anew.
        (
            vec![prompted(), Passes(3599), Hears(NOTICE), Passes(3599)],
            Yes,
        ),
        (vec![prompted(), Passes(3599), Prints, Passes(3599)], Yes),
        (
            vec![prompted(), Passes(3599), Types("a"), Passes(3599)],
            Yes,
        ),
        // The time in which the machine sleeps does not count.
        (vec![prompted(), Wakes], Yes),
        (vec![prompted(), Types("\x1b"), Wakes], Yes),
        // A single key that breaks it off, and then a screen that rests for ten seconds.
        (vec![prompted(), Types("\x1b"), Passes(9)], Yes),
        (vec![prompted(), Types("\x1b"), Passes(10)], No),
        (vec![prompted(), Types("\x03"), Passes(10)], No),
        (vec![prompted(), Types("\x1b[27u"), Passes(10)], No),
        (vec![prompted(), Types("\x1b[99;5u"), Passes(10)], No),
        (
            vec![prompted(), Types("\x1b"), Passes(9), Prints, Passes(9)],
            Yes,
        ),
        (
            vec![prompted(), Types("\x1b"), Passes(9), Prints, Passes(10)],
            No,
        ),
        // It stays over while the person writes the next message.
        (vec![prompted(), Types("\x1b"), Passes(10), Prints], No),
        (vec![prompted(), Types("\x1b"), Passes(10), Types("a")], No),
        // What is not such a key costs an hour of waiting.
        (vec![prompted(), Types("\x1b\x1b"), Passes(10)], Yes),
        (vec![prompted(), Types("\x1b[A"), Passes(10)], Yes),
        (vec![prompted(), Types("3"), Passes(3599)], Yes),
        (vec![prompted(), Types("\r"), Passes(3599)], Yes),
        // An arrow key whose bytes come in two parts, and what a terminal sends on its own.
        (
            vec![prompted(), Types("\x1b"), Types("[A"), Passes(3599)],
            Yes,
        ),
        (
            vec![prompted(), Types("\x1b"), Types("\x1b[O"), Passes(10)],
            No,
        ),
        // A hook can be on its way when the person presses the key, and opens the turn again.
        (
            vec![prompted(), Types("\x1b"), Hears(ended()), Passes(3599)],
            Yes,
        ),
        (
            vec![prompted(), Types("\x1b"), Passes(10), Hears(QUESTION)],
            Yes,
        ),
        (vec![prompted(), Types("\x1b"), Passes(10), prompted()], Yes),
        (
            vec![prompted(), Types("\x1b"), Passes(10), Hears(NOTICE)],
            No,
        ),
        // Its hook was never heard, so only the screen tells.
        (vec![Types("go\r")], Yes),
        (vec![Prints, Wakes], No),
    ];
    for (steps, expected) in table {
        let it = Played::new("secret");
        let watch = &it.terminal.watch;
        for step in &steps {
            match step {
                Hears(said) => drop(it.hears(said.clone()).unwrap()),
                Types(keys) => watch.in_session(|session, now| session.typed(keys.as_bytes(), now)),
                Prints => watch.in_session(Session::printed),
                Passes(seconds) => advance(Duration::from_secs(*seconds)).await,
                Wakes => watch.in_session(|session, now| {
                    session.sleeps_until(now, Duration::from_hours(24));
                }),
            }
        }
        assert_eq!(it.program.in_turn(), expected, "{steps:?}");
        let may_end = expected != Yes;
        assert_eq!(it.program.end_if_idle(Duration::ZERO), may_end, "{steps:?}");
        assert_eq!(it.program.end("Why."), may_end, "{steps:?}");
        assert_eq!(it.program.is_ending(), may_end, "{steps:?}");
    }
}

#[test]
fn a_message_that_comes_in_a_turn_is_known_as_that() {
    let it = Played::new("secret");
    let worked = |said| it.hears(said).unwrap().worked;
    assert!(!worked(Said::Prompted), "nobody has told of a turn before");
    // The person has typed ahead.
    assert!(worked(Said::Prompted));
    assert!(worked(ENDS));
    assert!(!worked(Said::Prompted));
    // Its hook says nothing of that.
    it.rests();
    assert!(!worked(Said::Prompted));
    assert!(worked(Said::Prompted));
}

#[test]
fn a_question_is_shown_until_its_hook_says_something_else() {
    use LeadState::{Answered, Asking, Working};
    for question in [QUESTION, choice()] {
        for (next, expected) in [
            (Said::Prompted, Working),
            (asks(runs("ls")), Working),
            (ended(), Working),
            (Said::Started, Working),
            (ENDS, Answered),
            (NOTICE, Asking),
        ] {
            let it = Played::new("secret");
            it.hears(Said::Prompted).unwrap();
            assert_eq!(it.program.shown(), Working);
            it.hears(question.clone()).unwrap();
            assert_eq!(it.program.shown(), Asking, "{question:?}");
            it.hears(next.clone()).unwrap();
            assert_eq!(it.program.shown(), expected, "{question:?} {next:?}");
        }
    }
}

#[test]
fn what_a_client_got_is_news_no_more() {
    let it = Played::new("secret");
    let all = || vec!["Said.".to_owned(), "New.".to_owned()];
    let left = || {
        let mut news = all();
        it.program.take_told(&mut news);
        news
    };
    assert_eq!(left(), all(), "nobody was there");
    drop(it.program.attach(TerminalSize::DEFAULT).unwrap());
    assert_eq!(left(), ["New."]);
    // The same can happen again.
    assert_eq!(left(), all());
}

/// Such as at the limit of an account, if its hook says nothing of that.
#[test]
fn a_turn_that_failed_at_once_is_not_shown_as_work_once_nothing_was_printed_for_a_minute() {
    for (quiet, expected) in [(10, LeadState::Working), (60, LeadState::Waiting)] {
        let it = Played::new("secret");
        it.hears(Said::Prompted).unwrap();
        it.terminal.watch.in_session(|session, now| {
            let printed = now - Duration::from_secs(quiet);
            *session = Session::new(printed, true);
            session.printed(printed);
        });
        assert_eq!(it.program.shown(), expected, "{quiet}");
    }
}

#[test]
fn it_is_silent_if_it_got_a_message_and_its_hook_never_said_anything() {
    let it = Played::new("secret");
    assert!(!it.program.is_silent(), "it has just started");
    let watch = &it.terminal.watch;
    watch.in_session(|session, now| session.typed(b"hello\r", now));
    assert!(it.program.is_silent());
    it.hears(Said::Started).unwrap();
    assert!(!it.program.is_silent());
}

#[test]
fn what_its_hook_says_of_the_conversation_is_kept() {
    let said = |session: Option<&str>, transcript: Option<&str>| Message {
        session: session.map(str::to_owned),
        transcript: transcript.map(PathBuf::from),
        said: Said::Started,
    };
    let kept = |it: &Played| {
        let mut talk = Talk::new(1);
        it.program.note(&mut talk);
        (talk.session, talk.transcript, talk.has_message)
    };
    let known = |session: &str, transcript: Option<&str>, has_message| {
        let transcript = transcript.map(PathBuf::from);
        (Some(session.to_owned()), transcript, has_message)
    };
    // The ID that Nook gave it is known before.
    let given = Talk {
        session: Some(SESSION.to_owned()),
        ..Talk::new(1)
    };
    for talk in [Talk::new(1), given] {
        let it = Played::in_talk("secret", &talk);
        let hears = |message: &Message| it.program.hear(message).unwrap().is_news;
        assert!(hears(&said(Some(SESSION), Some("/a.jsonl"))));
        let first = known(SESSION, Some("/a.jsonl"), false);
        assert_eq!(kept(&it), first);
        for nothing_new in [
            said(Some(SESSION), Some("/a.jsonl")),
            said(Some(SESSION), None),
            said(None, None),
            // Nobody knows of what this one is.
            said(Some("no ID"), Some("/b.jsonl")),
        ] {
            assert!(!hears(&nothing_new), "{nothing_new:?}");
            assert_eq!(kept(&it), first);
        }
        assert!(hears(&said(None, Some("/c.jsonl"))));
        assert_eq!(kept(&it), known(SESSION, Some("/c.jsonl"), false));

        // The person has begun another one there, or went on in an earlier one.
        assert!(hears(&said(Some(OTHER), None)));
        assert_eq!(kept(&it), known(OTHER, None, true));
        assert!(hears(&said(Some(OTHER), Some("/d.jsonl"))));
        assert_eq!(kept(&it), known(OTHER, Some("/d.jsonl"), true));
    }
    let it = Played::new("secret");
    it.hears(Said::Prompted).unwrap();
    assert_eq!(kept(&it), (None, None, true));
}

#[test]
fn it_may_change_no_file_and_push_nothing() {
    let it = Played::new("secret");
    let refused = |operation| match it.program.answer(&operation) {
        Answer::Refuse(refusal) => refusal,
        Answer::Allow => panic!("{operation:?} is allowed"),
    };
    let paths = vec!["readme".to_owned()];
    let edit = refused(Operation::Edit { paths });
    assert!(
        edit.reason
            .contains("the lead of a project changes no files")
    );
    assert!(edit.instead.contains("start a task"), "{}", edit.instead);
    let push = refused(runs("git push origin main"));
    assert_ne!(push, edit);
    let path = "readme".to_owned();
    for operation in [runs("git log"), Operation::Read { path }] {
        assert_eq!(it.program.answer(&operation), Answer::Allow);
    }
}

#[tokio::test(start_paused = true)]
async fn it_goes_on_for_a_while_after_the_last_client_has_left() {
    let limit = Duration::from_mins(10);
    let (almost, rest) = (Duration::from_secs(599), Duration::from_secs(1));
    let it = Played::new("secret");
    it.hears(Said::Started).unwrap();
    advance(almost).await;
    // A client that wants to attach needs a moment for that.
    assert!(it.program.stays());
    advance(almost).await;
    assert!(!it.program.end_if_idle(limit));

    let [one, two] = [(); 2].map(|()| it.program.attach(TerminalSize::DEFAULT).unwrap());
    drop(one);
    advance(limit * 2).await;
    assert!(!it.program.end_if_idle(limit), "the other one is there");
    drop(two);
    advance(almost).await;
    assert!(!it.program.end_if_idle(limit));
    advance(rest).await;
    it.hears(Said::Prompted).unwrap();
    assert!(!it.program.end_if_idle(limit), "it works");
    it.hears(ENDS).unwrap();
    assert!(!it.program.is_ending());
    assert!(it.program.end_if_idle(limit));
    let why = "Nook ended the program of the lead, because nobody was there for 10 minutes.";
    assert_eq!(it.program.close().as_deref(), Some(why));
}

#[test]
fn its_end_is_decided_once_and_then_its_hook_has_no_say() {
    let ended = |it: &Played| {
        assert!(it.program.is_ending());
        assert!(!it.program.stays());
        assert!(it.program.attach(TerminalSize::DEFAULT).is_none());
        assert_eq!(it.hears(Said::Prompted), None);
    };
    let it = Played::new("secret");
    it.hears(Said::Prompted).unwrap();
    assert!(!it.program.end("It works."));
    assert!(!it.program.is_ending() && it.program.stays());
    it.hears(ENDS).unwrap();
    assert!(it.program.end("First."));
    ended(&it);
    assert!(it.program.end("Second."), "it ends already");
    it.program.stop("Third.");
    assert_eq!(it.program.close().as_deref(), Some("First."));

    let it = Played::new("secret");
    it.hears(Said::Prompted).unwrap();
    it.program.stop("Also while it works.");
    ended(&it);
    assert_eq!(it.program.close().as_deref(), Some("Also while it works."));

    let it = Played::new("secret");
    assert_eq!(it.program.close(), None, "it has ended by itself");
    ended(&it);
}

#[tokio::test]
async fn whoever_waits_for_its_end_gets_that_also_afterwards() {
    let it = Played::new("secret");
    let waits = it.program.until_over();
    tokio::pin!(waits);
    tokio::select! {
        biased;
        () = &mut waits => panic!("it is not over"),
        () = std::future::ready(()) => {}
    }
    it.program.set_over();
    waits.await;
    it.program.until_over().await;
}
