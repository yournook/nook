use std::os::unix::process::ExitStatusExt as _;

use super::*;

#[test]
fn half_a_line_is_a_lost_connection_and_not_an_answer() {
    for sent in ["", r#"{"type":"po"#, r#"{"type":"pong"}"#] {
        let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
        for (host, expected) in [
            (None, "the daemon stopped before"),
            (Some(build), "the connection to build ended before"),
        ] {
            let (client, mut daemon) = UnixStream::pair().expect("a pair of sockets should open");
            daemon.write_all(sent.as_bytes()).unwrap();
            daemon.shutdown(Shutdown::Write).unwrap();
            let mut connection = Connection {
                reader: BufReader::new(client),
                host,
                is_carried: false,
                protocol: 0,
                version: String::new(),
            };

            let error = connection.request(&Request::Ping).unwrap_err();

            let said = error.to_string();
            assert!(said.starts_with(expected), "{said}");
            assert!(!Refusal::is_reason_of(&error), "{sent:?}: {error:#}");
        }
    }
}

#[test]
fn a_request_without_an_answer_says_whether_the_daemon_or_the_connection_is_gone() {
    let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
    let check = "; check what was done, and try again";
    for (kind, here, there) in [
        (
            io::ErrorKind::UnexpectedEof,
            format!("the daemon stopped before it answered{check}"),
            format!("the connection to build ended before the answer came{check}"),
        ),
        (
            io::ErrorKind::TimedOut,
            format!("the daemon does not answer{check}"),
            format!("the daemon on build does not answer{check}"),
        ),
        (
            io::ErrorKind::InvalidData,
            "could not talk to the daemon".to_owned(),
            "could not talk to the daemon".to_owned(),
        ),
    ] {
        assert_eq!(no_answer(None, false, &kind.into()), here);
        assert_eq!(no_answer(Some(&build), false, &kind.into()), there);
    }
}

#[test]
fn a_message_of_a_subscription_names_the_commands_for_the_other_machine() {
    let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
    for (host, expected) in [
        (Some(build), "`nook --host build project start`"),
        (None, "`nook project start`"),
    ] {
        let (client, mut daemon) = UnixStream::pair().expect("a pair of sockets should open");
        let refusal = Response::error(ErrorCode::RequestFailed, "`nook project start`");
        let followed = Response::Followed {
            project: "app".parse().unwrap(),
            news: Box::new(refusal),
        };
        let mut line = serde_json::to_vec(&followed).unwrap();
        line.push(b'\n');
        daemon.write_all(&line).unwrap();
        let connection = Connection {
            reader: BufReader::new(client),
            host,
            is_carried: false,
            protocol: 0,
            version: String::new(),
        };

        let (mut subscription, _following) = connection.follow_projects().unwrap();

        let Response::Followed { news, .. } = subscription.next().unwrap() else {
            panic!("it is about the project");
        };
        let Response::Error { message, .. } = *news else {
            panic!("it is the refusal");
        };
        assert_eq!(message, expected);
    }
}

/// The socket opens only once what an earlier daemon left is tidied up.
#[test]
fn a_daemon_that_is_not_ready_in_time_is_told_from_none() {
    let home = nook_test_support::TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    std::fs::create_dir_all(nook.root()).unwrap();
    let socket = nook.socket().display().to_string();
    let none = format!("the daemon did not answer on {socket} within 10 seconds: it failed");
    assert_eq!(no_daemon_yet(&nook, ": it failed"), none);

    let held = std::fs::File::create(nook.daemon_lock()).unwrap();
    held.lock().unwrap();

    let log = nook.daemon_log().display().to_string();
    let starts = format!(
        "the daemon runs, but it did not answer within 10 seconds. It can still be starting or \
         stopping. Try again in a moment. If that does not help, see {log}"
    );
    assert_eq!(no_daemon_yet(&nook, ""), starts);

    // It opens its socket before it answers.
    let _socket = std::os::unix::net::UnixListener::bind(nook.socket()).unwrap();
    let error = connect_within(&nook, Duration::from_millis(1))
        .err()
        .unwrap();
    assert_eq!(error.to_string(), starts);
}

/// To try again would not help.
#[test]
fn a_daemon_that_answers_with_nonsense_is_not_one_that_still_starts() {
    let home = nook_test_support::TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    std::fs::create_dir_all(nook.root()).unwrap();
    let socket = std::os::unix::net::UnixListener::bind(nook.socket()).unwrap();
    let daemon = std::thread::spawn(move || {
        let (mut client, _) = socket.accept().unwrap();
        std::io::Write::write_all(&mut client, b"nonsense\n").unwrap();
        // Until the client has read it and goes.
        let _ = std::io::Read::read_to_end(&mut client, &mut Vec::new());
    });
    let error = connect_within(&nook, START_TIMEOUT).err().unwrap();
    assert_eq!(error.to_string(), "the handshake with the daemon failed");
    daemon.join().unwrap();
}

#[test]
fn a_daemon_that_closed_before_the_timeout_is_set_is_stopping() {
    let (client, daemon) = UnixStream::pair().expect("a pair of sockets should open");
    drop(daemon);

    let attempt = handshake(client, START_TIMEOUT);
    let attempt = attempt.expect("a closed connection should be no error");

    assert!(matches!(attempt, Attempt::Stopping), "{attempt:?}");
}

#[test]
fn a_socket_that_is_not_connected_anymore_was_closed_by_the_daemon() {
    for errno in [Errno::NOTCONN, Errno::CONNRESET, Errno::PIPE, Errno::INVAL] {
        assert!(has_hung_up(&errno.into()), "{errno}");
    }
    for errno in [Errno::ACCESS, Errno::AGAIN] {
        assert!(!has_hung_up(&errno.into()), "{errno}");
    }
}

#[test]
fn a_handshake_waits_only_for_its_limit() {
    let (client, _daemon) = UnixStream::pair().expect("a pair of sockets should open");

    let error = handshake(client, Duration::from_millis(1)).unwrap_err();

    assert_eq!(error.to_string(), "the handshake with the daemon failed");
}

/// A daemon that gives these answers, one for each line, and closes after them. After a welcome,
/// it closes when this returns. Also what it was asked.
fn attempt_at(answers: Vec<Response>) -> (anyhow::Result<Attempt>, Vec<Request>) {
    let (client, mut daemon) = UnixStream::pair().expect("a pair of sockets should open");
    let is_welcome = matches!(answers.last(), Some(Response::Welcome { .. }));
    let _open = is_welcome.then(|| daemon.try_clone().unwrap());
    let daemon = std::thread::spawn(move || {
        let mut lines = BufReader::new(daemon.try_clone().unwrap());
        let mut asked = Vec::new();
        for answer in answers {
            let mut line = String::new();
            if lines.read_line(&mut line).unwrap() == 0 {
                break;
            }
            asked.push(serde_json::from_str(&line).unwrap());
            let mut answer = serde_json::to_vec(&answer).unwrap();
            answer.push(b'\n');
            daemon.write_all(&answer).unwrap();
        }
        asked
    });
    let attempt = attempt_over(client, START_TIMEOUT);
    (attempt, daemon.join().unwrap())
}

/// What a daemon with no active task answers, which stops after it if the client is newer.
fn mismatch(daemon_protocol: u32, client_protocol: u32) -> Response {
    let code = ErrorCode::VersionMismatch {
        daemon_protocol,
        client_protocol,
        active_tasks: 0,
    };
    Response::error(code, "another version")
}

const FIRST: Request = Request::Hello { protocol: 0 };

#[test]
fn no_daemon_of_another_version_learns_of_a_newer_client() {
    for version in [1, PROTOCOL_VERSION - 1, PROTOCOL_VERSION + 1] {
        let answer = mismatch(version, 0);
        assert!(!answer.stops_the_daemon());
        // It would also answer a second hello, which must not come.
        let (attempt, asked) = attempt_at(vec![answer, mismatch(version, PROTOCOL_VERSION)]);
        let Ok(Attempt::OtherVersion {
            daemon_protocol,
            active_tasks: 0,
        }) = attempt
        else {
            panic!("{attempt:?}");
        };
        assert_eq!(daemon_protocol, version);
        assert_eq!(asked, [FIRST]);
    }
}

#[test]
fn a_daemon_of_the_same_version_gets_the_real_hello_after_the_first() {
    let welcome = Response::Welcome {
        protocol: PROTOCOL_VERSION,
        version: "0.1.0".to_owned(),
    };
    let (attempt, asked) = attempt_at(vec![mismatch(PROTOCOL_VERSION, 0), welcome]);
    let Ok(Attempt::Ready(mut connection)) = attempt else {
        panic!("{attempt:?}");
    };
    // The network can have broken, so nobody can say that the daemon stopped.
    let error = connection.request(&Request::Ping).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the connection ended before the answer came; check what was done, and try again"
    );
    let real = Request::Hello {
        protocol: PROTOCOL_VERSION,
    };
    assert_eq!(asked, [FIRST, real]);
}

#[test]
fn a_daemon_that_hangs_up_in_either_hello_is_stopping() {
    for answers in [vec![], vec![mismatch(PROTOCOL_VERSION, 0)]] {
        let (attempt, _) = attempt_at(answers);
        assert!(matches!(attempt, Ok(Attempt::Stopping)), "{attempt:?}");
    }
}

#[test]
fn a_daemon_that_answers_the_first_hello_with_something_else_gets_no_second() {
    let (attempt, asked) = attempt_at(vec![Response::Pong, Response::Pong]);
    let error = attempt.unwrap_err().to_string();
    assert_eq!(error, "the daemon answered the handshake with Pong");
    assert_eq!(asked, [FIRST]);
}

#[test]
fn a_daemon_that_does_not_answer_the_first_hello_in_time_is_not_stopping() {
    let (client, _daemon) = UnixStream::pair().expect("a pair of sockets should open");

    let error = attempt_over(client, Duration::from_millis(1)).unwrap_err();

    assert_eq!(error.to_string(), "the handshake with the daemon failed");
}

#[test]
fn more_has_arrived_as_long_as_a_whole_message_waits() {
    let (client, mut daemon) = UnixStream::pair().expect("a pair of sockets should open");
    daemon
        .write_all(b"{\"type\":\"pong\"}\n{\"type\":\"pong\"}\n")
        .unwrap();
    let mut subscription = Subscription {
        reader: BufReader::new(client),
        host: None,
        place: SessionPlace::default(),
    };
    subscription.next().unwrap();
    assert!(subscription.has_more());
    subscription.next().unwrap();
    assert!(!subscription.has_more());
}

#[test]
fn a_daemon_is_started_again_only_if_it_was_stopped_or_found_another_one() {
    let exited = |code: i32| ExitStatus::from_raw(code << 8);
    assert!(is_to_start_again(exited(0)));
    assert!(is_to_start_again(exited(EXIT_ALREADY_RUNNING.into())));
    assert!(!is_to_start_again(exited(1)));
    let killed = ExitStatus::from_raw(9);
    assert!(!is_to_start_again(killed));
}

#[test]
fn a_daemon_has_stopped_once_nobody_or_the_next_one_has_the_lock() {
    let [stopped, next] = [7, 8].map(Pid::from_raw);
    for (holder, signaled, expected) in [
        (LockHolder::Nobody, None, true),
        (LockHolder::Nobody, stopped, true),
        (LockHolder::Daemon(stopped), None, false),
        (LockHolder::Daemon(stopped), stopped, false),
        (LockHolder::Daemon(next), stopped, true),
        // The next one may not have written its ID yet, but the first one cannot be told from it.
        (LockHolder::Daemon(None), stopped, false),
    ] {
        let found = has_released(holder, signaled);
        assert_eq!(found, expected, "{holder:?} {signaled:?}");
    }
}

/// Otherwise nook would start a daemon beside one that it only cannot reach.
#[test]
fn only_a_socket_on_which_nobody_listens_means_that_no_daemon_runs() {
    let home = nook_test_support::TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    assert!(connect_to(&nook).unwrap().is_none());

    // The system refuses a path that is this long.
    let nook = NookDir::new(home.path().join("n".repeat(200)));
    let error = connect_to(&nook).unwrap_err().to_string();
    let says = format!("could not connect to {}", nook.socket().display());
    assert_eq!(error, says);
}

/// The enter must not come before the end of a text that takes several messages.
#[test]
fn a_long_text_is_submitted_once_with_its_last_part() {
    let (client, daemon) = UnixStream::pair().expect("a pair of sockets should open");
    let text = vec![b'x'; SessionWriter::MAX_INPUT + 1];

    SessionWriter::new(client).submit(&text).unwrap();

    let sent: Vec<SessionInput> = BufReader::new(daemon)
        .lines()
        .take(2)
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    let first = SessionInput::Input {
        bytes: vec![b'x'; SessionWriter::MAX_INPUT],
    };
    let last = SessionInput::Submit { bytes: vec![b'x'] };
    assert!(sent == [first, last], "it was sent in other parts");
}
