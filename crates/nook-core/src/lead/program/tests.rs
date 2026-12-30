use nook_agent::beginning;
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
    Said::Ended {
        call,
        end,
        leaves_running: false,
    }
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

#[test]
fn a_lead_makes_tasks_only_for_a_message_until_that_turn_is_over() {
    let prompted = || Said::Prompted;
    for (said, made) in [
        (vec![], None),
        (vec![Said::Started], None),
        // Such as a job of the program that ends.
        (vec![asks(runs("ls"))], None),
        (vec![prompted()], Some(0)),
        (vec![prompted(), asks(runs("ls")), ended()], Some(0)),
        (vec![prompted(), Said::Started, QUESTION, NOTICE], Some(0)),
        (vec![prompted(), ENDS], None),
        (vec![prompted(), ENDS, asks(runs("ls"))], None),
        (vec![prompted(), Said::Interrupted], None),
        (vec![prompted(), Said::Interrupted, ended()], None),
        (vec![prompted(), ENDS, prompted()], Some(0)),
        // The second one can have begun the next turn, but it can also have got into this one, and
        // then a job begins the next one.
        (vec![prompted(), prompted(), ENDS], None),
    ] {
        let it = Played::new("secret");
        for said in &said {
            it.hears(said.clone()).unwrap();
        }
        assert_eq!(it.program.made(), made, "{said:?}");
        it.program.has_made_one();
        assert_eq!(it.program.made(), made.map(|made| made + 1), "{said:?}");
        it.hears(Said::Prompted).unwrap();
        assert_eq!(it.program.made(), Some(0), "{said:?}");
    }
}

/// The message with which Nook has started it is none of the person, and what comes later is one only if
/// somebody was there to send it.
/// docs/lead.md#what-it-may-do-without-being-asked
#[test]
fn a_message_of_nook_gives_a_lead_no_task_and_ends_with_its_turn() {
    let it = Played::new("secret");
    assert_eq!(it.program.made_woken(), None);
    it.program.wake(wake(), wake().text.clone());
    let made = || (it.program.made_woken(), it.program.made());
    it.hears(Said::Started).unwrap();
    assert_eq!(made(), (None, None));
    it.hears_with(Some(&beginning(&wake().text)), Said::Prompted)
        .unwrap();
    assert_eq!(made(), (Some(0), None));
    it.program.has_listed(&"app".parse().unwrap());
    it.hears(asks(runs("ls"))).unwrap();
    assert_eq!(made(), (Some(1), None));
    it.hears(ENDS).unwrap();
    assert_eq!(made(), (None, None));

    // Nobody is there who could have sent this.
    it.hears(Said::Prompted).unwrap();
    assert_eq!(made(), (None, None));
    it.hears(ENDS).unwrap();
    let there = it.program.attach(TerminalSize::DEFAULT).unwrap();
    it.hears(Said::Prompted).unwrap();
    assert_eq!(made(), (None, Some(0)));
    it.hears(ENDS).unwrap();
    // They have typed it and left.
    it.terminal
        .watch
        .in_session(|session, now| session.typed(b"go on\r", now));
    drop(there);
    it.hears(Said::Prompted).unwrap();
    assert_eq!(made(), (None, Some(0)));
    // A list for them counts as a task does.
    it.program.has_listed(&"app".parse().unwrap());
    assert_eq!(made(), (None, Some(1)));
}

/// A message of Nook that is longer than what a hook tells of one.
fn wake() -> Arc<Wake> {
    Arc::new(Wake {
        text: "This is from Nook.\n".repeat(20),
        ..Wake::default()
    })
}

/// The hook can miss the message of Nook. The next one is of the person then, for whom a list only waits.
/// docs/lead.md#what-it-may-do-without-being-asked
#[test]
fn the_first_message_of_a_woken_lead_is_of_the_person_unless_it_has_the_text_of_nook() {
    let whole = wake().text.clone();
    for (text, is_nook) in [
        (Some(beginning(&whole)), true),
        (None, false),
        (Some(String::new()), false),
        (Some("This".to_owned()), false),
        (Some("Which issues can begin?".to_owned()), false),
        (Some(format!("Look: {}", beginning(&whole))), false),
    ] {
        for is_there in [true, false] {
            let it = Played::new("secret");
            it.program.wake(wake(), whole.clone());
            let there = is_there.then(|| it.program.attach(TerminalSize::DEFAULT).unwrap());
            it.hears_with(text.as_deref(), Said::Prompted).unwrap();
            let made = (it.program.made_woken(), it.program.made());
            let of_nook = is_nook.then_some(0);
            // Without anybody there, a command of the lead could have said it.
            let of_person = (!is_nook && is_there).then_some(0);
            assert_eq!(made, (of_nook, of_person), "{text:?} {is_there}");
            drop(there);
        }
    }
    // A short one is told as a whole.
    assert!(is_message("Look.\n", "Look.") && !is_message("Look.\n", "Loo"));
}

/// The person can have put something around the message in the arguments of the agent.
#[test]
fn a_message_of_nook_is_known_by_the_text_that_was_sent() {
    let sent = format!("Answer briefly. {}", wake().text);
    for (text, made) in [(&sent, Some(0)), (&wake().text, None)] {
        let it = Played::new("secret");
        it.program.wake(wake(), sent.clone());
        it.hears_with(Some(&beginning(text)), Said::Prompted)
            .unwrap();
        assert_eq!(it.program.made_woken(), made, "{text}");
    }
}

/// A person who breaks it off does not want it again. Another message ends the answer to that of Nook too.
/// Until then, nobody has to tell of an end.
#[test]
fn an_answer_to_nook_is_over_however_it_ends() {
    for then in [Said::Interrupted, Said::Prompted, ENDS] {
        let it = Played::doubted("Trust them.");
        it.program.wake(wake(), wake().text.clone());
        let broken_off = it.hears(Said::Interrupted).unwrap().broken_off;
        assert_eq!(broken_off, None, "it has not begun");
        assert!(!it.program.hears_ends());
        it.hears_with(Some(&beginning(&wake().text)), Said::Prompted)
            .unwrap();
        assert!(it.program.hears_ends());
        let broken_off = it.hears(then.clone()).unwrap().broken_off;
        let expected = (then == Said::Interrupted).then(|| (wake(), Vec::new()));
        assert_eq!(broken_off, expected, "{then:?}");
        assert_eq!(it.program.made_woken(), None);
        assert_eq!(it.program.hears_ends(), then == ENDS, "{then:?}");
        // It counts once.
        assert_eq!(it.hears(Said::Interrupted).unwrap().broken_off, None);
    }
}

/// What can happen to a program.
#[derive(Debug)]
enum Then {
    Hears(Said),
    /// A client sends this in one go.
    Types(&'static str),
    /// Its screen moves once.
    Prints,
    /// Its screen moves as it does while the lead works.
    Works,
    /// So many seconds pass while the machine does not sleep.
    Passes(u64),
    /// Its screen rests.
    Rests,
    /// The machine has slept for a day.
    Wakes,
}

/// Whether Nook may end a program, which only its hook and the time decide. Each line has what
/// happens, and what holds then.
#[tokio::test(start_paused = true)]
async fn a_program_in_a_turn_goes_on_until_its_hook_says_the_end_or_nothing_happens_for_an_hour() {
    use InTurn::{No, Unclear, Yes};
    use Then::{Hears, Passes, Prints, Rests, Types, Wakes, Works};
    let prompted = || Hears(Said::Prompted);
    let broken_off = || Hears(Said::Interrupted);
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
        // Once it was broken off, a message that was waiting can begin another turn without a word.
        (vec![prompted(), broken_off()], Yes),
        (vec![prompted(), broken_off(), Passes(9)], Yes),
        (vec![prompted(), broken_off(), Passes(10)], No),
        (vec![prompted(), broken_off(), Works, Passes(9)], Yes),
        (vec![prompted(), broken_off(), Works, Passes(10)], No),
        // The ten seconds begin with that, and end while the machine is awake.
        (vec![prompted(), Rests, broken_off()], Yes),
        (vec![prompted(), broken_off(), Wakes], Yes),
        (vec![prompted(), broken_off(), Hears(NOTICE), Rests], No),
        (vec![prompted(), broken_off(), prompted(), Rests], Yes),
        (vec![prompted(), broken_off(), Hears(ended()), Rests], Yes),
        (vec![prompted(), broken_off(), Hears(ENDS)], No),
        (
            vec![prompted(), broken_off(), Hears(ENDS), prompted(), Rests],
            Yes,
        ),
        (vec![broken_off()], No),
        // A screen that rests is not enough by itself.
        (vec![prompted(), Rests], Yes),
        // The end can be missed. Also a question is not over before the hour.
        (vec![prompted(), Passes(3599)], Yes),
        (vec![prompted(), Passes(3600)], Unclear),
        (vec![prompted(), Hears(QUESTION), Passes(3599)], Yes),
        (vec![prompted(), Hears(QUESTION), Passes(3600)], Unclear),
        (vec![prompted(), Hears(choice()), Passes(3599)], Yes),
        (vec![prompted(), Hears(ENDS), Passes(3600)], No),
        // A hook, a screen that works, and a key each begin the hour anew.
        (
            vec![prompted(), Passes(3599), Hears(NOTICE), Passes(3599)],
            Yes,
        ),
        (vec![prompted(), Passes(3599), Works, Passes(3599)], Yes),
        (
            vec![prompted(), Passes(3599), Types("a"), Passes(3599)],
            Yes,
        ),
        // A clock on the screen and what a terminal sends on its own do not.
        (vec![prompted(), Passes(3599), Prints, Passes(1)], Unclear),
        (
            vec![prompted(), Passes(3599), Types("\x1b[O"), Passes(1)],
            Unclear,
        ),
        // The time in which the machine sleeps does not count.
        (vec![prompted(), Wakes], Yes),
        // No key ends it. With the keys of vim, Esc does not break anything off.
        (vec![prompted(), Types("\x1b"), Passes(3599)], Yes),
        (vec![prompted(), Types("\x03"), Passes(3599)], Yes),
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
                Works => watch.in_session(|session, now| {
                    let before = |millis| now - Duration::from_millis(millis);
                    *session = Session::new(before(9_000), false);
                    session.typed(b"go\r", before(3_000));
                    for time in (0..=2_500).rev().step_by(100) {
                        session.printed(before(time));
                    }
                }),
                Passes(seconds) => advance(Duration::from_secs(*seconds)).await,
                Rests => it.rests(),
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
    // If it was broken off, that turn is over at once.
    assert!(worked(Said::Interrupted));
    assert!(!worked(Said::Prompted));
    // A message that was waiting has begun another one, as the screen shows.
    let draws = |typed: Option<&str>| {
        it.terminal.watch.in_session(|session, now| {
            for time in (0..=3_000).rev().step_by(100) {
                let now = now + Duration::from_secs(60) - Duration::from_millis(time);
                if let Some(keys) = typed {
                    session.typed(keys.as_bytes(), now);
                }
                session.printed(now);
            }
        });
    };
    // It can also only draw what the person types, after something that it drew on its own.
    assert!(worked(Said::Interrupted));
    it.terminal.watch.in_session(|session, now| {
        session.printed(now + Duration::from_millis(56_500));
    });
    draws(Some("a"));
    assert!(!worked(Said::Prompted));
    assert!(worked(Said::Interrupted));
    draws(None);
    assert!(worked(Said::Prompted));
    // Otherwise a screen that rests says nothing.
    it.rests();
    assert!(worked(Said::Prompted));
}

#[test]
fn a_lead_that_was_broken_off_while_nobody_was_there_has_not_answered() {
    let it = Played::new("secret");
    it.hears(Said::Prompted).unwrap();
    it.hears(Said::Interrupted).unwrap();
    it.rests();
    assert_eq!(it.program.shown(), LeadState::Waiting);
    it.hears(ENDS).unwrap();
    assert_eq!(it.program.shown(), LeadState::Answered);
}

#[test]
fn what_nook_did_for_the_lead_is_an_answer_if_nobody_is_there() {
    for is_there in [true, false] {
        let it = Played::new("secret");
        it.hears(Said::Started).unwrap();
        it.rests();
        let client = is_there.then(|| it.program.attach(TerminalSize::DEFAULT).unwrap());
        it.program.has_done_something();
        drop(client);
        let expected = if is_there {
            LeadState::Waiting
        } else {
            LeadState::Answered
        };
        assert_eq!(it.program.shown(), expected, "{is_there}");
    }
}

/// Also if its screen has not shown yet how it looks while it works.
#[test]
fn a_lead_that_was_broken_off_waits_as_soon_as_it_is_quiet() {
    let it = Played::new("secret");
    it.terminal.watch.in_session(|session, now| {
        *session = Session::new(now - Duration::from_secs(30), false);
        session.typed(b"go\r", now - Duration::from_secs(20));
    });
    it.hears(Said::Prompted).unwrap();
    it.terminal.watch.in_session(|session, now| {
        assert!(
            !session
                .activity(now + Duration::from_secs(20))
                .waits_for_user
        );
    });
    it.hears(Said::Interrupted).unwrap();
    it.terminal.watch.in_session(|session, now| {
        assert!(
            session
                .activity(now + Duration::from_secs(20))
                .waits_for_user
        );
    });
}

/// Its screen may not have shown yet that it works, such as after an Enter that Nook does not know.
#[test]
fn a_lead_that_waited_works_as_soon_as_it_got_a_message() {
    let it = Played::new("secret");
    it.rests();
    it.hears(Said::Started).unwrap();
    assert_eq!(it.program.shown(), LeadState::Waiting);
    it.hears(Said::Prompted).unwrap();
    assert_eq!(it.program.shown(), LeadState::Working);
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
            (Said::Interrupted, Working),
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
        let mut record = Record {
            said: all(),
            ..Record::default()
        };
        it.program.take_told(&mut record);
        record.said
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

/// Codex runs only those hooks that the person trusts, and that can be all but the one for messages.
#[test]
fn it_hears_no_messages_if_something_came_that_needs_one_before_any() {
    let hears = |it: &Played, said: &[Said]| {
        for said in said {
            it.hears(said.clone()).unwrap();
        }
        (it.program.hears_messages(), it.program.is_silent())
    };
    let reads = || asks(runs("ls"));
    for (said, does_hear, is_silent) in [
        (vec![], false, false),
        // None of them needs a message.
        (vec![Said::Started], false, false),
        (vec![Said::Started, NOTICE, Said::Interrupted], false, false),
        (vec![Said::Started, reads()], false, true),
        (vec![ENDS], false, true),
        (vec![reads(), Said::Started, ENDS], false, true),
        (vec![reads(), Said::Prompted], true, false),
        // Such as a job that ends later.
        (vec![Said::Prompted, ENDS, reads()], true, false),
    ] {
        let doubted = Played::doubted("Trust them.");
        assert_eq!(hears(&doubted, &said), (does_hear, is_silent), "{said:?}");
        // Without a doubt, a job can have begun that turn.
        let expected = (!said.is_empty(), false);
        assert_eq!(hears(&Played::new("secret"), &said), expected, "{said:?}");
    }
}

/// Nobody knows then what its hook does not tell of, until it tells of a message.
#[test]
fn a_program_whose_hooks_are_in_doubt_is_looked_at_as_if_they_were_off() {
    let it = Played::doubted("Trust them.");
    let kept = || {
        let mut talk = Talk {
            may_miss: true,
            ..Talk::new(1)
        };
        it.program.note(&mut talk);
        talk.may_miss
    };
    it.hears(Said::Started).unwrap();
    assert_eq!(it.program.doubt(), Some("Trust them."));
    assert!(!it.program.hears_messages() && kept());
    assert!(!it.program.is_silent(), "it got no message yet");
    // It has answered without a tool.
    let watch = &it.terminal.watch;
    watch.in_session(|session, now| session.typed(b"hello\r", now));
    assert!(it.program.is_silent());

    // It uses one, and no hook says that the turn is over.
    it.hears(asks(runs("ls"))).unwrap();
    assert_eq!(it.program.in_turn(), InTurn::Yes);
    it.rests();
    assert_eq!(it.program.in_turn(), InTurn::No);
    assert!(it.program.is_silent());

    it.hears(Said::Prompted).unwrap();
    assert!(it.program.doubt().is_some(), "it may still miss the end");
    assert!(!it.program.hears_ends());
    assert!(it.program.hears_messages() && !it.program.is_silent() && !kept());
    it.rests();
    assert_eq!(it.program.in_turn(), InTurn::Yes);

    it.hears(ENDS).unwrap();
    assert!(it.program.hears_ends());
    assert!(
        Played::new("secret").program.hears_ends(),
        "without a doubt"
    );
}

/// The copy is brought up to date for it then.
#[test]
fn the_first_message_that_a_doubted_hook_tells_of_comes_to_a_program_that_did_not_work() {
    let sends = |before: &[Said]| {
        let it = Played::doubted("Trust them.");
        for said in before {
            it.hears(said.clone()).unwrap();
        }
        let watch = &it.terminal.watch;
        watch.in_session(|session, now| session.typed(b"hello\r", now));
        it.hears(Said::Prompted).unwrap().worked
    };
    assert!(!sends(&[Said::Started]));
    assert!(!sends(&[]));
    // It is in a turn whose message its hook has missed.
    assert!(sends(&[Said::Started, asks(runs("ls"))]));
}

/// Codex can run each of them without the others, and what is missing then is in the doubt.
#[test]
fn a_doubt_is_over_once_the_hook_has_told_of_a_message_an_operation_and_an_end() {
    let it = Played::doubted("Trust them.");
    assert!(it.program.may_miss() && !it.program.has_begun());
    it.hears(ENDS).unwrap();
    assert!(it.program.doubt().is_some() && it.program.may_miss());
    assert!(it.program.has_begun());
    it.hears(Said::Prompted).unwrap();
    assert!(!it.program.may_miss());

    let all = [Said::Prompted, asks(runs("ls")), ENDS];
    for missing in 0..all.len() {
        let it = Played::doubted("Trust them.");
        for (_, said) in all.iter().enumerate().filter(|(at, _)| *at != missing) {
            it.hears(said.clone()).unwrap();
        }
        assert!(it.program.doubt().is_some(), "{:?}", all[missing]);
        it.hears(all[missing].clone()).unwrap();
        assert_eq!(it.program.doubt(), None);
    }
    assert!(!Played::new("secret").program.may_miss());
}

#[test]
fn what_its_hook_says_of_the_conversation_is_kept() {
    let said = |session: Option<&str>, transcript: Option<&str>| Message {
        session: session.map(str::to_owned),
        transcript: transcript.map(PathBuf::from),
        text: None,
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
    let changes_none = "Nothing was changed, because a lead changes no files.";
    assert_eq!(edit.reason, changes_none);
    let makes = "make one with the tool add_task.";
    assert!(edit.instead.ends_with(makes), "{}", edit.instead);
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

/// A line that was typed before can be about something else than what the person sees now.
#[test]
fn what_was_typed_before_the_end_of_a_turn_is_not_sure_after_it() {
    for (said, is_sure) in [
        (ENDS, false),
        (Said::Interrupted, false),
        (Said::Started, false),
        (Said::Prompted, true),
        (Said::Notifies { needs_answer: true }, true),
    ] {
        let it = Played::new("secret");
        let watch = &it.program.terminal.watch;
        watch.in_session(|session, now| session.typed(b"1\r", now));
        it.hears(said.clone()).unwrap();
        assert_eq!(it.program.take_line().unwrap().is_sure, is_sure, "{said:?}");
    }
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
