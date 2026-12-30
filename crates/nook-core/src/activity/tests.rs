use std::fs::{self, File};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_test_support::TempHome;

use super::{Activity, Session, Watch};
use crate::task_log::run_dir;
use crate::turn::WAITS_AFTER;

fn at(millis: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_hours(1) + Duration::from_millis(millis)
}

#[test]
fn it_is_quiet_one_minute_after_its_last_sign_and_never_if_it_has_given_none() {
    let activity = |last_output, last_operation| Activity {
        last_output,
        last_operation,
        waits_for_user: false,
    };
    let (long_ago, last) = (Some(at(0)), Some(at(60_000)));
    for activity in [
        activity(last, None),
        activity(None, last),
        activity(long_ago, last),
        activity(last, long_ago),
    ] {
        assert_eq!(activity.quiet_for(at(59_999)), None);
        assert_eq!(activity.quiet_for(at(119_999)), None);
        let quiet = Some(Duration::from_secs(60));
        assert_eq!(activity.quiet_for(at(120_000)), quiet);
    }
    assert_eq!(activity(None, None).quiet_for(at(600_000)), None);
}

#[test]
fn a_step_last_printed_when_one_of_its_logs_changed() {
    let home = TempHome::new();
    let logs = run_dir(home.path(), 2);
    assert_eq!(Activity::of_logs(&logs, None), None);
    fs::create_dir(&logs).unwrap();
    let write = |name: &str, text: &str, time: u64| {
        let path = logs.join(name);
        fs::write(&path, text).unwrap();
        let file = File::options().append(true).open(path).unwrap();
        file.set_modified(at(time)).unwrap();
    };
    let printed = || Activity::of_logs(&logs, None).map(|activity| activity.last_output);

    write("setup.stdout", "installs", 1);
    write("setup.stderr", "", 1);
    assert_eq!(printed(), None, "nothing is said about the setup");
    write("agent.stdout", "", 2);
    write("agent.stderr", "", 2);
    assert_eq!(printed(), Some(None));
    write("agent.stdout", "works", 3);
    assert_eq!(printed(), Some(Some(at(3))));
    write("agent.stderr", "warns", 4);
    assert_eq!(printed(), Some(Some(at(4))));
    write("agent.stdout", "works on", 5);
    assert_eq!(printed(), Some(Some(at(5))));
    write("check-1.stdout", "", 6);
    write("check-1.stderr", "", 6);
    assert_eq!(printed(), Some(None), "the gate has printed nothing");
    write("teardown.stdout", "drops", 7);
    write("teardown.stderr", "", 7);
    assert_eq!(printed(), None, "the task has ended");
}

#[test]
fn a_session_tells_when_the_agent_printed_and_that_it_waits() {
    let mut session = Session::new(at(0), false);
    let nothing = Activity {
        last_output: None,
        last_operation: None,
        waits_for_user: false,
    };
    assert_eq!(session.activity(at(0)), nothing);
    session.printed(at(100));
    let drawn = |waits_for_user| Activity {
        last_output: Some(at(100)),
        last_operation: None,
        waits_for_user,
    };
    assert_eq!(session.activity(at(9_999)), drawn(false));
    assert_eq!(session.activity(at(10_000)), drawn(true));

    // Another size and a key are no answer.
    session.resized(at(20_000));
    for now in (20_100..20_500).step_by(100) {
        session.printed(at(now));
    }
    session.typed(b"y", at(21_000));
    session.printed(at(21_100));
    session.typed(b"\x1b\r", at(22_000));
    assert!(session.activity(at(22_000)).waits_for_user);
    session.typed(b"\r", at(23_000));
    assert!(!session.activity(at(23_000)).waits_for_user);
    // It has work now, and nothing tells how it looks while it works.
    assert!(!session.activity(at(90_000)).waits_for_user);
}

/// Without an Enter that Nook knows, as from some terminals.
#[test]
fn an_agent_that_says_that_it_got_a_message_does_not_wait() {
    let waits = |session: &Session, now| session.activity(at(now)).waits_for_user;
    let mut session = Session::new(at(0), false);
    session.asks();
    assert!(waits(&session, 20_000));
    session.got_message(at(20_000));
    assert!(!session.seems_to_ask());
    assert!(!waits(&session, 29_900));

    // The user can have broken it off before it says so.
    session.typed(b"go\r", at(30_000));
    session.typed(b"\x1b", at(30_100));
    session.got_message(at(30_200));
    assert!(!waits(&session, 40_100));
    assert!(waits(&session, 40_200));
}

/// It can be broken off before its screen has shown how it looks while it works.
#[test]
fn an_agent_that_was_broken_off_waits_once_it_is_quiet() {
    for (key, waits) in [
        ("\x1b", true),
        ("\x03", true),
        ("\x1b[27u", true),
        ("\x1b[99;5u", true),
        ("\x1b[A", false),
        ("a", false),
    ] {
        let mut session = Session::new(at(0), false);
        session.typed(b"go\r", at(20_000));
        session.printed(at(20_100));
        session.typed(key.as_bytes(), at(21_000));
        assert!(!session.activity(at(30_000)).waits_for_user, "{key:?}");
        assert_eq!(
            session.activity(at(30_100)).waits_for_user,
            waits,
            "{key:?}"
        );
        session.typed(b"and\r", at(40_000));
        assert!(!session.activity(at(90_000)).waits_for_user, "{key:?}");
    }
}

#[test]
fn a_question_is_open_until_a_key_or_the_agent_or_its_screen_shows_that_it_is_over() {
    let asked = || {
        let mut session = Session::new(at(0), false);
        // It works until it asks.
        for now in (1_000..=4_000).step_by(100) {
            session.printed(at(now));
        }
        assert!(!session.seems_to_ask());
        session.asks();
        assert!(session.seems_to_ask());
        session
    };
    let mut session = asked();
    session.goes_on();
    assert!(!session.seems_to_ask());

    for (key, is_over) in [
        ("\r", true),
        ("go on\r", true),
        ("\x1b", true),
        ("\x03", true),
        ("\x1b[B", false),
        ("a", false),
    ] {
        let mut session = asked();
        session.typed(key.as_bytes(), at(20_000));
        assert_eq!(session.seems_to_ask(), !is_over, "{key:?}");
    }

    // It draws the question first, right after it has worked. Later, a short movement can be anything.
    for start in [4_100, 20_000] {
        for (time, is_over) in [(1_900, false), (2_000, true)] {
            let mut session = asked();
            for now in (start..=start + time).step_by(100) {
                session.printed(at(now));
            }
            assert_eq!(session.seems_to_ask(), !is_over, "{start} {time}");
        }
    }
}

#[test]
fn what_an_agent_draws_for_another_size_is_no_work() {
    for (is_resized, waits) in [(true, true), (false, false)] {
        let mut session = Session::new(at(0), false);
        if is_resized {
            session.resized(at(20_000));
        }
        // For 2.1 seconds, of which 1.7 are longer after the size than an answer to it.
        for now in (20_100..=22_200).step_by(100) {
            session.printed(at(now));
        }
        let waits_now = session.activity(at(22_200)).waits_for_user;
        assert_eq!(waits_now, waits, "{is_resized}");
    }
}

#[test]
fn an_answer_to_a_dialog_gives_no_work() {
    let mut session = Session::new(at(0), false);
    session.typed(b"\r", at(1_000));
    assert!(session.activity(at(11_000)).waits_for_user);
    assert!(!session.was_told());

    session.typed(b"go\r", at(12_000));
    session.typed(b"\r", at(13_000));
    assert!(session.was_told());
    assert!(!session.activity(at(90_000)).waits_for_user);
}

#[test]
fn a_watch_looks_at_the_session_while_there_is_one_and_at_the_logs_otherwise() {
    let home = TempHome::new();
    let logs = run_dir(home.path(), 1);
    fs::create_dir_all(&logs).unwrap();
    let watch = Watch::default();
    assert_eq!(watch.activity(), None);
    watch.in_session(|_, _| panic!("there is no session"));
    assert!(!watch.end_session());
    watch.follow(logs.clone());
    assert_eq!(watch.activity(), None);
    fs::write(logs.join("agent.stdout"), "works").unwrap();
    fs::write(logs.join("agent.stderr"), "").unwrap();
    let of_logs = watch.activity().unwrap();
    assert!(of_logs.last_output.is_some());

    for (has_work, is_told) in [(true, false), (false, true)] {
        watch.begin_session(has_work);
        let nothing = watch.activity().unwrap();
        assert_eq!(nothing.last_output, None);
        // A clone looks at the same session.
        watch.clone().in_session(|session, _| {
            let long_ago = at(0);
            session.printed(long_ago);
            if is_told {
                session.typed(b"go\r", long_ago);
            }
        });
        assert_eq!(watch.activity().unwrap().last_output, Some(at(0)));
        assert_eq!(watch.end_session(), is_told);
        assert_eq!(watch.activity(), Some(of_logs));
    }
}

#[test]
fn a_watch_tells_of_the_last_operation_only_while_an_agent_works_on_its_own() {
    let home = TempHome::new();
    let logs = run_dir(home.path(), 1);
    fs::create_dir_all(&logs).unwrap();
    let watch = Watch::default();
    watch.follow(logs.clone());
    fs::write(logs.join("agent.stdout"), "").unwrap();
    fs::write(logs.join("agent.stderr"), "").unwrap();
    let last_operation = || watch.activity().unwrap().last_operation;
    assert_eq!(last_operation(), None);
    for time in [1, 2] {
        watch.clone().heard_operation(at(time));
        assert_eq!(last_operation(), Some(at(time)));
    }
    watch.heard_operation(at(1));
    assert_eq!(last_operation(), Some(at(2)), "it was told of late");

    watch.begin_session(true);
    watch.heard_operation(at(3));
    assert_eq!(last_operation(), None, "the screen tells in a conversation");
    watch.end_session();
    assert_eq!(last_operation(), Some(at(3)));

    watch.wait_for_nook(true);
    let asked = SystemTime::now();
    assert!(last_operation() >= Some(asked), "it waits all the time");
    watch.wait_for_nook(false);
    let over = SystemTime::now();
    assert!(last_operation() >= Some(asked) && last_operation() <= Some(over));
    fs::write(logs.join("check-1.stdout"), "").unwrap();
    assert_eq!(last_operation(), None, "a gate has no operations");
}

/// #644: Nook looks for conflicts again while an agent can change something.
#[test]
fn an_agent_rests_only_between_operations_that_it_tells_of() {
    let watch = Watch::default();
    assert_eq!(watch.rests_since(), None, "it has told of nothing");
    let call = |name: &str| Some(name.to_owned());
    watch.heard_operation(at(1));
    watch.begin_operation(call("a"));
    watch.begin_operation(call("b"));
    watch.end_operation("a".to_owned());
    assert_eq!(watch.rests_since(), None, "b goes on");
    watch.heard_operation(at(2));
    watch.end_operation("b".to_owned());
    assert_eq!(watch.rests_since(), Some(at(2)));

    watch.begin_session(true);
    assert_eq!(watch.rests_since(), None, "a person talks to it");
    watch.end_session();
    watch.begin_operation(None);
    watch.end_operation("c".to_owned());
    assert_eq!(watch.rests_since(), None, "nobody can tell its end");
}

/// Whether what a client sent, in these parts, has a message in it.
fn has_message(parts: &[&str]) -> bool {
    let mut session = Session::new(at(0), false);
    for part in parts {
        session.typed(part.as_bytes(), at(0));
    }
    session.was_told()
}

#[test]
fn what_ctrl_u_leaves_in_an_earlier_row_is_a_message() {
    assert!(has_message(&["fix it\nnow\x15", "\r"]));
}

#[test]
fn a_line_with_text_is_a_message_once_it_is_sent() {
    let sent: [&[&str]; 9] = [
        &["fix it\r"],
        &["g", "o", "\r"],
        &["\x1b[200~a\rb\x1b[201~", "\r"],
        // It can choose an entry or bring back an earlier line.
        &["\x1b[A", "\r"],
        &["exit 3\r"],
        &["more\rexit\r"],
        // The terminal answers in the middle of a line.
        &["go", "\x1b[?1;2c", "\r"],
        &["\x1b[?1;2cgo\r"],
        &["ab\x7f\r"],
    ];
    for parts in sent {
        assert!(has_message(parts), "{parts:?}");
    }
}

/// The line that is there for whoever asks, after a client sent these parts.
fn line_of(parts: &[&str]) -> Option<String> {
    let mut session = Session::new(at(0), false);
    for part in parts {
        session.typed(part.as_bytes(), at(0));
    }
    let line = session.take_line();
    assert_eq!(session.take_line(), None, "it is there once");
    line.map(|line| {
        assert!(line.is_sure, "{parts:?}");
        String::from_utf8(line.text).unwrap()
    })
}

/// docs/lead.md#tasks-from-issues
#[test]
fn a_line_that_may_not_be_a_whole_new_message_is_not_sure() {
    // What is typed before a turn ends, what after it, and whether the last line is sure.
    for (before, after, is_sure) in [
        ("", "1 3\r", true),
        ("go\r", "1 3\r", true),
        // It waited until the turn was over.
        ("1 3\r", "", false),
        // The key said no to a question, or the line was begun before the answer.
        ("3", "1 3\r", false),
        ("3", "1 3\r1 3\r", true),
        // The message has a line before it.
        ("", "Do not add these:\\\r1 3\r", false),
        ("", "a\\\rb\\\r1 3\r", false),
        ("", "a\\\rb\r1 3\r", true),
        ("", "\\a\r1 3\r", true),
        // The key chose something in the list of a command.
        ("", "/model\r2", true),
        ("", "/model\r21 3\r", false),
        ("", "a/b\r1 3\r", true),
        // The editor erases only in the row of the cursor, and the row before that stays.
        ("", "Do not add these:\n1 3\x151 2\r", false),
        ("", "Do not add these:\n1 3\x15\x15\x7f1 2\r", false),
        ("", "Do not add these: \x151 2\r", true),
        // What these keys leave depends on where the cursor is: Ctrl+A, Ctrl+K, Ctrl+W, and Tab.
        ("", "1 3 4\x01\x0b1 2\r", false),
        ("", "1 3 4\x171 2\r", false),
        ("", "1\t2\r", false),
        // It holds only for the line that it is in.
        ("", "a\x17\r1 3\r", true),
    ] {
        let mut session = Session::new(at(0), false);
        session.typed(before.as_bytes(), at(0));
        session.doubts_line();
        session.typed(after.as_bytes(), at(0));
        let line = session.take_line().unwrap();
        assert_eq!(line.is_sure, is_sure, "{before:?} {after:?}");
    }
}

/// A client sends such a key alone. After it, the cursor can be anywhere, or another message is there.
/// docs/lead.md#tasks-from-issues
#[test]
fn no_key_makes_a_line_sure_again_after_an_escape_sequence() {
    // Shift+Enter, Alt+Enter, an arrow, Alt+Backspace, Escape twice, and a paste.
    for escape in [
        "\x1b[13;2u",
        "\x1b\r",
        "\x1b[D",
        "\x1b\x7f",
        "\x1b\x1b",
        "\x1b[200~4\x1b[201~",
    ] {
        for erases in [
            "",
            "\x15",
            "\x03",
            "\x7f\x7f\x7f\x7f\x7f\x7f\x7f\x7f\x7f\x7f\x7f\x7f\x7f",
        ] {
            let mut session = Session::new(at(0), false);
            for part in ["4", escape, erases, "1 2\r"] {
                session.typed(part.as_bytes(), at(0));
            }
            let line = session.take_line().unwrap();
            assert!(!line.is_sure, "{escape:?} {erases:?}");
            session.typed(b"1 2\r", at(0));
            assert!(session.take_line().unwrap().is_sure, "{escape:?}");
        }
    }
}

#[test]
fn ctrl_u_leaves_the_rows_before_that_of_the_cursor_as_they_were() {
    let mut session = Session::new(at(0), false);
    session.typed(b"1\n4\x153\r", at(0));
    assert_eq!(session.take_line().unwrap().text, b"1\n3");
}

/// It went into a menu, of which the agent says nothing.
#[tokio::test(start_paused = true)]
async fn a_line_of_which_the_agent_says_nothing_for_a_while_is_dropped() {
    for (seconds, is_there) in [(29, true), (30, false)] {
        let mut session = Session::new(at(0), false);
        session.typed(b"1\r", at(0));
        tokio::time::advance(Duration::from_secs(seconds)).await;
        assert_eq!(session.take_line().is_some(), is_there, "{seconds}");
    }
}

#[test]
fn the_last_line_that_a_person_sent_is_there_once() {
    for (parts, expected) in [
        (&["1 3\r"][..], Some("1 3")),
        (&["1", " ", "4\x7f3", "\r"], Some("1 3")),
        // Backspace erases a whole character, however many bytes it has.
        (&["é1", "\x7f\x7f", "1 3あ😀\x7f\x7f\r"], Some("1 3")),
        (&["\x7f1\x7f\x7f2\r"], Some("2")),
        (&["1 4\x151 3\r"], Some("1 3")),
        (&["1 4\x031 3\r"], Some("1 3")),
        (&["1\r", "2\r"], Some("2")),
        (&["1\r", "fix it"], Some("1")),
        // Whoever leaves with it did not send the one before to anybody anymore.
        (&["1\r", "/exit\r"], None),
        (&["1\r", "\r"], None),
        (&["1 3"], None),
        (&["\x1b[?1;2c", "\r"], None),
    ] {
        assert_eq!(line_of(parts).as_deref(), expected, "{parts:?}");
    }
}

#[test]
fn what_answers_a_question_of_the_agent_is_no_line_for_nook() {
    let mut session = Session::new(at(0), false);
    session.asks();
    session.typed(b"1\r", at(0));
    assert_eq!(session.take_line(), None);
    // The question is over with it.
    session.typed(b"1\r", at(0));
    let line = session.take_line().unwrap();
    assert_eq!((&line.text[..], line.is_sure), (&b"1"[..], true));
}

#[test]
fn leaving_and_what_was_not_sent_is_no_message() {
    let not_sent: [&[&str]; 10] = [
        &["fix it"],
        &["\r", " \r"],
        &["/", "e", "x", "i", "t", "\r"],
        &["/quit\r"],
        &["exit\r"],
        &["quit \r"],
        &["a", "\x7f", "\r"],
        &["fix\x15", "\r"],
        &["fix", "\x03", "/exit\r"],
        &["\x1b\r"],
    ];
    for parts in not_sent {
        assert!(!has_message(parts), "{parts:?}");
    }
}

#[test]
fn what_the_terminal_sends_on_its_own_is_no_message() {
    for own in [
        "\x1b[I",
        "\x1b[O",
        "\x1b[<0;3;4M",
        "\x1b[?62;22c",
        "\x1b[>0;276;0c",
        "\x1b]11;rgb:0000/0000/0000\x07",
        "\x1bP1$r0m\x1b\\",
        "\x1b[3;4R",
        "\x1b[0n",
    ] {
        assert!(!has_message(&[own, "\r"]), "{own:?}");
    }
    assert!(has_message(&["n", "\r"]) && has_message(&["R", "\r"]));
}

#[test]
fn it_is_the_same_after_it_was_sent() {
    for (last_output, last_operation, text) in [
        (
            Some(at(5)),
            Some(at(6)),
            r#"{"last_output_ms":3600005,"last_operation_ms":3600006,"waits_for_user":true}"#,
        ),
        (
            None,
            None,
            r#"{"last_output_ms":null,"last_operation_ms":null,"waits_for_user":true}"#,
        ),
    ] {
        let activity = Activity {
            last_output,
            last_operation,
            waits_for_user: true,
        };
        assert_eq!(serde_json::to_string(&activity).unwrap(), text);
        assert_eq!(serde_json::from_str::<Activity>(text).unwrap(), activity);
    }
}

/// The answers to what the user does hide whether the agent works.
#[test]
fn nothing_rests_while_the_user_does_something() {
    let now = at(0);
    let does: [fn(&mut Session, SystemTime); 3] = [
        |session, now| session.typed(b"a", now),
        |session, now| session.typed(b"\x1b[<64;1;1M", now),
        Session::resized,
    ];
    for does in does {
        let mut session = Session::new(now, true);
        session.interrupted(now);
        session.passes(WAITS_AFTER);
        assert!(session.has_rested());
        does(&mut session, now);
        assert!(!session.has_rested());
        session.passes(WAITS_AFTER);
        assert!(session.has_rested());
    }
}
