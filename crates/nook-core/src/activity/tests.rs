use std::fs::{self, File};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_test_support::TempHome;

use super::{Activity, Session, Watch};
use crate::task_log::run_dir;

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

#[test]
fn an_agent_waited_for_a_message_if_it_did_when_the_user_sent_that() {
    let mut session = Session::new(at(0), false);
    assert!(!session.take_waited(at(5_000)), "it has just started");
    // Not every terminal sends Enter in the same way, so this can come without one.
    assert!(session.take_waited(at(10_000)));
    session.typed(b"go\r", at(20_000));
    assert!(!session.activity(at(20_000)).waits_for_user);
    assert!(session.take_waited(at(20_100)));
    assert!(!session.take_waited(at(20_200)), "that was one message");
    session.typed(b"and\r", at(20_300));
    assert!(!session.take_waited(at(20_400)));

    // A message that the user sent before the dialog can come right after its answer.
    let mut session = Session::new(at(0), false);
    session.typed(b"\r", at(20_000));
    assert!(!session.take_waited(at(20_100)));
}

/// Without an Enter that Nook knows, as from some terminals.
#[test]
fn an_agent_that_says_that_it_got_a_message_does_not_wait() {
    let waits = |session: &Session, now| session.activity(at(now)).waits_for_user;
    let mut session = Session::new(at(0), false);
    session.asks(at(19_000));
    assert!(waits(&session, 20_000));
    session.got_message(at(20_000));
    assert_eq!(session.asks_for(at(20_000)), None);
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
        // Several in one read.
        ("\x1b\x1b", true),
        ("\x1b\x1b\x1b", true),
        ("a\x1b", true),
        ("\x1b[A\x03", true),
        ("\x1bOA\x1b", true),
        ("\x1bq\x1b", true),
        ("\x1b[27u\x1b[27;1:3u", true),
        ("\x1b[A\x1b[27u", true),
        ("\x1b[200~a\x1b[201~\x1b", true),
        // With caps lock, num lock, and both.
        ("\x1b[27;65u", true),
        ("\x1b[27;129u", true),
        ("\x1b[27;193u", true),
        ("\x1b[99;69u", true),
        ("\x1b[99:67;133:2u", true),
        ("\x1b[A", false),
        ("\x1bOA", false),
        ("\x1b\x1b[A", false),
        ("\x1b\x1bOA", false),
        ("\x1bq", false),
        ("\x1b[27", false),
        // With shift, without ctrl, another key, and when it is let go.
        ("\x1b[27;2u", false),
        ("\x1b[99u", false),
        ("\x1b[99;7u", false),
        ("\x1b[98;5u", false),
        ("\x1b[27;1:3u", false),
        ("\x1b[27;5;99~", true),
        ("\x1b[27;5;98~", false),
        ("\x1b[28;5;99~", false),
        ("\x1b[27;5~", false),
        ("\x1b[200~\x03\x1b[201~", false),
        ("\x1b[200~\x03", false),
        ("\x1b]11;a\x1b\\", false),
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
        assert_eq!(session.asks_for(at(1_000)), None);
        // It works, and then its screen rests with the question on it.
        for now in (1_000..=4_000).step_by(100) {
            session.printed(at(now));
        }
        session.asks(at(10_000));
        session
    };
    let mut session = asked();
    for (now, seconds) in [(10_000, 0), (70_000, 60), (9_000, 0)] {
        let expected = Some(Duration::from_secs(seconds));
        assert_eq!(session.asks_for(at(now)), expected, "{now}");
    }
    session.goes_on();
    assert_eq!(session.asks_for(at(70_000)), None);

    for (key, is_over) in [
        ("\x1b", true),
        ("\x1b\x1b", true),
        ("\x1b[27;129u", true),
        ("\x03", true),
        ("\r", true),
        ("go on\r", true),
        ("\x1b[B", false),
        ("a", false),
        ("\x1b\r", false),
    ] {
        let mut session = asked();
        session.typed(key.as_bytes(), at(20_000));
        assert_eq!(session.asks_for(at(20_000)).is_none(), is_over, "{key:?}");
    }

    // A short movement can be anything, such as the answer to a key.
    for (until, is_over) in [(21_900, false), (22_000, true)] {
        let mut session = asked();
        for now in (20_000..=until).step_by(100) {
            session.printed(at(now));
        }
        assert_eq!(session.asks_for(at(until)).is_none(), is_over, "{until}");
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

/// Whether what a client sent, in these parts, has a message in it.
fn has_message(parts: &[&str]) -> bool {
    let mut session = Session::new(at(0), false);
    for part in parts {
        session.typed(part.as_bytes(), at(0));
    }
    session.was_told()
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
