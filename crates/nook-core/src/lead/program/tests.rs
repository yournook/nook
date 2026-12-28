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

#[test]
fn it_works_from_a_message_or_an_operation_on_until_the_end_of_the_turn() {
    let it = Played::new("secret");
    assert!(it.program.works() && !it.program.is_heard());
    let worked = |said| it.hears(said).unwrap().worked;
    assert!(worked(Said::Started), "nobody knew that before");
    assert!(it.program.is_heard() && !it.program.works());

    assert!(!worked(Said::Prompted));
    assert!(it.program.works());
    // The person has typed ahead.
    assert!(worked(Said::Prompted));
    assert!(worked(ENDS));
    assert!(!it.program.works());
    // A job that ends can wake it without a message.
    assert!(!worked(asks(runs("ls"))));
    assert!(it.program.works());
    let call = "1".to_owned();
    let end = nook_agent::OperationEnd::Succeeded;
    assert!(worked(Said::Ended { call, end }));
    assert!(it.program.works());
    assert!(worked(ENDS));
    assert!(!worked(Said::Started));
}

#[test]
fn a_turn_that_the_person_broke_off_is_over_once_the_screen_rests() {
    let it = Played::new("secret");
    it.hears(Said::Prompted).unwrap();
    assert!(it.program.works());
    // Its hook says nothing of that.
    it.rests();
    assert!(!it.program.works());

    // To press Enter wakes it before its hook tells of the message.
    let types = |bytes| {
        let watch = &it.terminal.watch;
        watch.in_session(|session, now| session.typed(bytes, now));
    };
    types(b"go on\r");
    assert!(it.program.works());
    assert!(!it.hears(Said::Prompted).unwrap().worked);
    // The next message comes while it answers this one.
    types(b"and\r");
    assert!(it.hears(Said::Prompted).unwrap().worked);
}

/// Such as at the limit of an account, of which its hook can say nothing.
#[test]
fn a_turn_that_failed_at_once_is_over_once_nothing_was_printed_for_a_minute() {
    for (quiet, works) in [(10, true), (60, false)] {
        let it = Played::new("secret");
        it.hears(Said::Prompted).unwrap();
        it.terminal.watch.in_session(|session, now| {
            let printed = now - Duration::from_secs(quiet);
            *session = Session::new(printed, true);
            session.printed(printed);
        });
        assert_eq!(it.program.works(), works, "{quiet}");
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
