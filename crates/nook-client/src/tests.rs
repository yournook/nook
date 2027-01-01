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
        assert_eq!(no_answer(None, &kind.into()), here);
        assert_eq!(no_answer(Some(&build), &kind.into()), there);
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
