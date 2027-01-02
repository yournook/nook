use std::fs::{self, File};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_test_support::TempHome;

use super::{Activity, Session, Watch, keys_in, of_logs};
use crate::records::task_log::run_dir;

fn at(millis: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_hours(1) + Duration::from_millis(millis)
}

#[test]
fn a_step_last_printed_when_one_of_its_logs_changed() {
    let home = TempHome::new();
    let logs = run_dir(home.path(), 2);
    assert_eq!(of_logs(&logs, None), None);
    fs::create_dir(&logs).unwrap();
    let write = |name: &str, text: &str, time: u64| {
        let path = logs.join(name);
        fs::write(&path, text).unwrap();
        let file = File::options().append(true).open(path).unwrap();
        file.set_modified(at(time)).unwrap();
    };
    let printed = || of_logs(&logs, None).map(|activity| activity.last_output);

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
    assert!(!session.activity(at(90_000)).waits_for_user);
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
fn what_an_agent_draws_for_another_size_is_no_work() {
    for (is_resized, waits) in [(true, true), (false, false)] {
        let mut session = Session::new(at(0), false);
        if is_resized {
            session.resized(at(20_000));
        }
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

    fs::write(logs.join("check-1.stdout"), "").unwrap();
    assert_eq!(last_operation(), None, "a gate has no operations");
}

fn has_message(parts: &[&str]) -> bool {
    let mut session = Session::new(at(0), false);
    for part in parts {
        session.typed(&keys_in(part.as_bytes()), at(0));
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
        &["\x1b[A", "\r"],
        &["exit 3\r"],
        &["more\rexit\r"],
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
fn a_key_counts_also_beside_what_the_terminal_sends() {
    for (sent, keys) in [
        ("\x1b[I\r", "\r"),
        ("y\x1b[O", "y"),
        ("\x1b[<0;3;4Ma\x1b[<0;3;4mb", "ab"),
        ("\x1b]11;rgb:0/0/0\x1b\\\x1b[A", "\x1b[A"),
        ("\x1bP1$r0m\x07\x1b", "\x1b"),
        ("\x1b[3;4R\x1b[0n\x1b[27u", "\x1b[27u"),
        // The rest of it can come later.
        ("\x1b[<0;3", ""),
        ("\x1b]11;rgb", ""),
        ("\x1b[<0;3\r", "\x1b[<0;3\r"),
        ("\x1b[200~go\x1b[201~", "\x1b[200~go\x1b[201~"),
        ("\x1bOP", "\x1bOP"),
        ("\x1b[", "\x1b["),
        ("", ""),
    ] {
        let got = String::from_utf8(keys_in(sent.as_bytes())).unwrap();
        assert_eq!(got, keys, "{sent:?}");
    }
}

#[test]
fn a_key_that_types_nothing_leaves_no_unsent_text() {
    let mut session = Session::new(at(0), false);
    for (key, unsent) in [
        ("\x1b", false),
        ("\x1b[27u", false),
        ("\x1b[Z", false),
        ("\x1b[I", false),
        ("yes", true),
        ("\x1b", true),
        ("\x1b[99;5u", false),
        // The prompt before the last one may come back.
        ("\x1b[A", true),
        ("\x03", false),
        ("go\r", false),
    ] {
        session.typed(&keys_in(key.as_bytes()), at(0));
        assert_eq!(!session.unsent().is_empty(), unsent, "{key:?}");
    }
    // It answers a dialog.
    session.answered(b"2", at(0));
    session.answered(b"\r", at(0));
    assert_eq!(session.unsent(), b"");
}
