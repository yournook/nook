use std::io::Read as _;
use std::net::TcpListener;
use std::time::SystemTime;

use super::*;
use crate::noise::greet;

fn new_key() -> PrivateKey {
    PrivateKey::generate().unwrap()
}

#[test]
fn a_device_pairs_once_and_then_talks_to_the_daemon() {
    let fake = Fake::new();
    let host = fake.host();
    let invitation = invitation(&host, Rights::Look);
    assert!(host.has_valid_code());
    assert_eq!(invitation.computer_name(), "My Mac");
    assert_eq!(invitation.rights(), Rights::Look);

    let key = new_key();
    let record = pair(&invitation, &key, "My\n phone\u{202e}").unwrap();

    assert!(!host.has_valid_code());
    assert_eq!(record.name, "My Mac");
    assert_eq!(record.rights, Rights::Look);
    let devices = host.devices();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].name, "My  phone");
    assert_eq!(devices[0].id, key.public());
    assert!(devices[0].last_seen.is_none() && !devices[0].is_connected);

    let computer = RemoteComputer::new(key, record, |_| {});
    let mut connection = ready(computer.connect().unwrap());
    assert_eq!(connection.request(&Request::Ping).unwrap(), Response::Pong);
    let devices = host.devices();
    assert!(devices[0].last_seen.is_some() && devices[0].is_connected);

    drop(connection);
    fake.until(|| !host.devices()[0].is_connected);
    assert_eq!(count(&host), 0);
}

#[test]
fn a_code_that_was_used_or_is_over_or_wrong_pairs_nobody() {
    let fake = Fake::new();
    let host = fake.host();
    let refused = |invitation: &Invitation| {
        let result = pair(invitation, &new_key(), "Other");
        matches!(result, Err(Error::CodeNotAccepted))
    };

    let used = invitation(&host, Rights::Look);
    pair(&used, &new_key(), "First").unwrap();
    assert!(refused(&used));

    let replaced = invitation(&host, Rights::Look);
    let canceled = invitation(&host, Rights::Look);
    assert!(refused(&replaced));
    host.cancel_code();
    assert!(refused(&canceled));

    let mut wrong = invitation(&host, Rights::Look);
    wrong.token[31] ^= 1;
    assert!(refused(&wrong));
    assert!(host.has_valid_code(), "a wrong one does not use it up");

    let over = invitation(&host, Rights::Look);
    lock(&host.shared.inner).code.as_mut().unwrap().valid_until = SystemTime::now();
    assert!(!host.has_valid_code());
    assert!(refused(&over));

    assert_eq!(host.devices().len(), 1);
}

#[test]
fn only_one_of_two_devices_that_use_a_code_at_once_is_paired() {
    let fake = Fake::new();
    let host = fake.host();
    let invitation = invitation(&host, Rights::Look);
    let both = [(); 2].map(|()| {
        let invitation = invitation.clone();
        thread::spawn(move || pair(&invitation, &new_key(), "x").is_ok())
    });
    let paired = both.map(|one| one.join().unwrap());
    assert!(paired[0] ^ paired[1]);
    assert_eq!(host.devices().len(), 1);
}

#[test]
fn a_device_that_pairs_again_is_in_the_list_once_with_its_new_rights() {
    let fake = Fake::new();
    let host = fake.host();
    let (key, record) = paired(&host, Rights::Everything);
    let computer = RemoteComputer::new(key.clone(), record, |_| {});
    let mut before = Raw::new(&computer);

    let newly = || {
        let devices = host.take_newly_paired().into_iter();
        devices.map(|it| it.name).collect::<Vec<_>>()
    };
    assert_eq!(newly(), ["My phone"]);
    assert!(pair(&invitation(&host, Rights::Look), &key, "Again").is_ok());
    assert_eq!(newly(), ["Again"]);
    assert_eq!(newly(), [] as [&str; 0]);

    assert!(before.answer().is_none());
    let devices = host.devices();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].rights, Rights::Look);
}

/// The first message, as somebody in the network can record it.
fn recorded(key: &PrivateKey, computer: PublicKey, token: Option<&[u8; 32]>) -> Vec<u8> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let recorder = thread::spawn(move || {
        let mut first = vec![0; 97];
        listener.accept().unwrap().0.read_exact(&mut first).unwrap();
        first
    });
    assert!(greet(&stream, key, &computer, token, soon()).is_err());
    recorder.join().unwrap()
}

#[test]
fn a_first_message_that_is_sent_again_does_nothing() {
    let fake = Fake::new();
    let host = fake.host();
    let (key, record) = paired(&host, Rights::Everything);
    let code = invitation(&host, Rights::Everything);
    for first in [
        recorded(&key, record.key, None),
        recorded(&new_key(), record.key, Some(&code.token)),
    ] {
        let mut stream = tcp(&host);
        stream.write_all(&first).unwrap();
        stream.read_exact(&mut [0; 48]).unwrap();
        // Any word that the sender could make up.
        stream.write_all(&[0, 32]).unwrap();
        stream.write_all(&[7; 32]).unwrap();
        assert_eq!(stream.read(&mut [0]).unwrap(), 0);
    }
    assert!(host.has_valid_code());
    assert_eq!(host.devices().len(), 1);
    assert!(host.devices()[0].last_seen.is_none());
    assert!(fake.got.try_recv().is_err(), "the daemon was not asked");
}

#[test]
fn a_device_that_nobody_paired_is_not_accepted() {
    let fake = Fake::new();
    let host = fake.host();
    let (key, record) = paired(&host, Rights::Everything);
    let stranger = RemoteComputer::new(new_key(), record.clone(), |_| {});
    let error = stranger.connect().unwrap_err();
    assert!(matches!(error, Error::NotAccepted { .. }), "{error}");

    // The device does not talk to another computer at the same address either.
    let other = ComputerRecord {
        key: new_key().public(),
        ..record
    };
    let error = RemoteComputer::new(key, other, |_| {})
        .connect()
        .unwrap_err();
    assert!(matches!(error, Error::NotAccepted { .. }), "{error}");
    assert!(fake.got.try_recv().is_err(), "the daemon was not asked");
}

#[test]
fn a_computer_without_a_daemon_or_with_another_one_says_so() {
    let fake = Fake::without_daemon();
    let host = fake.host();
    let computer = remote(&host, Rights::Look);
    let has_no_daemon = || matches!(computer.connect(), Err(Error::NoDaemon { .. }));
    assert!(has_no_daemon());
    // A daemon that was killed leaves its socket.
    drop(UnixListener::bind(fake.socket()).unwrap());
    assert!(fake.socket().exists());
    assert!(has_no_daemon());
    // One that stops closes the connection without a word.
    fs::remove_file(fake.socket()).unwrap();
    let stops = UnixListener::bind(fake.socket()).unwrap();
    let stopping = thread::spawn(move || drop(stops.accept().unwrap()));
    assert!(has_no_daemon());
    stopping.join().unwrap();

    let fake = Fake::speaking(PROTOCOL_VERSION + 1);
    let host = fake.host();
    let error = remote(&host, Rights::Look).connect().unwrap_err();
    assert!(matches!(error, Error::OtherVersion { .. }), "{error}");
}
