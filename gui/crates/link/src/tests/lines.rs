use std::io;

use nook_protocol::protocol::{MAX_LINE_BYTES, SessionInput};
use nook_protocol::task::TaskId;
use nook_protocol::terminal::TerminalSize;

use super::*;
use crate::gate::{Gate, Step};

const PING: &str = r#"{"type":"ping"}"#;
const ATTACH: &str = r#"{"type":"attach","project":"app","task":7,"rows":24,"cols":80}"#;
const INPUT: &str = r#"{"type":"input","bytes":"bHM="}"#;

/// What goes to the daemon, what is answered, and whether the connection goes on.
fn taken(sent: &[u8]) -> (Vec<String>, Vec<Response>, bool) {
    let mut gate = Gate::new(PublicKey([7; 32]), 3);
    let (mut passed, mut answers) = (Vec::new(), Vec::new());
    let mut act = |step| -> io::Result<()> {
        match step {
            Step::Pass(line) => passed.push(String::from_utf8(line).unwrap()),
            Step::Answer(line) => answers.push(serde_json::from_slice(&line).unwrap()),
        }
        Ok(())
    };
    // In parts, as a network can deliver it.
    let goes_on = { sent.chunks(1000) }.all(|part| gate.take(part, &mut act).is_ok());
    (passed, answers, goes_on)
}

fn lines(lines: &[&str]) -> Vec<u8> {
    let lines = lines.iter().flat_map(|line| [line, "\n"]);
    lines.collect::<String>().into_bytes()
}

fn passes(sent: &[&str]) -> (usize, bool) {
    let (passed, _, goes_on) = taken(&lines(sent));
    (passed.len(), goes_on)
}

#[test]
fn the_daemon_gets_what_was_understood_and_not_what_was_sent() {
    let sent = r#" { "type" : "ping", "secret": 1 } "#;
    let (passed, answers, _) = taken(&lines(&[sent]));
    assert_eq!(passed, [format!("{PING}\n")]);
    assert_eq!(answers, []);
}

#[test]
fn a_broken_line_ends_the_connection_and_one_that_was_cut_goes_nowhere() {
    for broken in ["", "nonsense", r#"{"type":"nope"}"#, INPUT] {
        let (passed, goes_on) = passes(&[broken]);
        assert!(passed == 0 && !goes_on, "{broken}");
    }
    let (passed, answers, goes_on) = taken(PING.as_bytes());
    assert!(passed.is_empty() && answers.is_empty() && goes_on);
}

#[test]
fn a_line_that_is_too_long_is_refused_and_the_next_one_counts() {
    let mut sent = vec![b'a'; 3 * MAX_LINE_BYTES];
    sent.extend(lines(&["", PING]));
    let (passed, answers, goes_on) = taken(&sent);
    assert_eq!(answers, [Response::line_too_long()]);
    assert!(passed.len() == 1 && goes_on);

    // The longest that is allowed.
    let spaces = " ".repeat(MAX_LINE_BYTES - PING.len());
    let longest = format!("{PING}{spaces}");
    assert_eq!(passes(&[&longest]), (1, true));
}

#[test]
fn after_a_request_that_takes_over_only_its_own_lines_pass() {
    let subscribe = r#"{"type":"subscribe","project":"app"}"#;
    let unsubscribe = r#"{"type":"unsubscribe","project":"app"}"#;
    let watch = r#"{"type":"watch_usage"}"#;
    assert_eq!(passes(&[subscribe, unsubscribe, subscribe]), (3, true));
    assert_eq!(passes(&[subscribe, PING]), (1, false));
    assert_eq!(passes(&[watch, PING]), (1, false));
    assert_eq!(passes(&[ATTACH, INPUT, INPUT]), (3, true));
    assert_eq!(passes(&[ATTACH, INPUT, PING]), (2, false));
    let terminal = r#"{"type":"attach_terminal","project":"app","rows":24,"cols":80}"#;
    assert_eq!(passes(&[terminal, INPUT, INPUT]), (3, true));
    assert_eq!(passes(&[terminal, INPUT, PING]), (2, false));
}

#[test]
fn a_hello_that_would_stop_the_daemon_never_reaches_it() {
    let newer = Request::Hello {
        protocol: PROTOCOL_VERSION + 1,
    };
    let newer = serde_json::to_string(&newer).unwrap();
    let (passed, answers, goes_on) = taken(&lines(&[&newer]));
    assert!(passed.is_empty() && goes_on);
    let expected = ErrorCode::VersionMismatch {
        daemon_protocol: PROTOCOL_VERSION,
        client_protocol: PROTOCOL_VERSION + 1,
        active_tasks: 3,
    };
    assert!(matches!(&answers[..], [Response::Error { code, .. }] if *code == expected));
}

#[test]
fn a_device_cannot_say_that_another_one_opens_a_terminal_and_closes_only_by_name() {
    let open = r#"{"type":"open_terminal","project":"app","task":7,"device":"another"}"#;
    let (passed, _, goes_on) = taken(&lines(&[
        open,
        r#"{"type":"open_terminal","project":"app"}"#,
    ]));
    let me = PublicKey([7; 32]).to_string();
    assert!(passed.len() == 2 && goes_on);
    for line in passed {
        let request = serde_json::from_str(&line).unwrap();
        let Request::OpenTerminal { device, .. } = request else {
            panic!("{request:?}");
        };
        assert_eq!(device.as_ref(), Some(&me));
    }

    let close = r#"{"type":"close_terminals_of_device","device":"another"}"#;
    let (passed, answers, _) = taken(&lines(&[close]));
    assert_eq!(passed, [""; 0]);
    assert!(
        matches!(&answers[..], [Response::Error { .. }]),
        "{answers:?}"
    );
}

#[test]
fn what_was_typed_before_a_detach_still_arrives() {
    let fake = Fake::new();
    let host = fake.host();
    let connection = ready(remote(&host).connect().unwrap());
    let task = TaskId::new(7).unwrap();
    let (mut session, keys) = connection
        .attach("app".parse().unwrap(), task, TerminalSize::DEFAULT)
        .unwrap();
    fake.until(|| host.is_in_conversation());
    keys.input(b"ls").unwrap();

    keys.detach();

    assert_eq!(fake.line(), ATTACH);
    let input: SessionInput = serde_json::from_str(&fake.line()).unwrap();
    let typed = SessionInput::Input {
        bytes: b"ls".to_vec(),
    };
    assert_eq!(input, typed);
    assert_eq!(fake.next(), Got::End);
    // What the agent printed before that can still come.
    while session.next().is_ok() {}
    fake.until(|| count(&host) == 0);
    assert!(!host.is_in_conversation());
}

#[test]
fn a_device_that_only_looks_is_in_no_conversation() {
    let fake = Fake::new();
    let host = fake.host();
    let mut raw = Raw::new(&remote(&host));
    raw.send(r#"{"type":"watch_usage"}"#);
    fake.line();
    // The host has gone on to it, because this ends the connection.
    raw.send(PING);
    fake.until(|| count(&host) == 0 || host.is_in_conversation());
    assert!(!host.is_in_conversation());
}
