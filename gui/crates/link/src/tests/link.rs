use std::io::{ErrorKind, Read as _};
use std::net::{Shutdown, TcpListener};
use std::sync::Mutex;

use nook_protocol::task::TaskId;
use nook_protocol::task_text::TaskText;

use super::*;
use crate::device::receive_all;
use crate::host::serve::write_line;
use crate::host::{MOST_UNKNOWN, MOST_UNKNOWN_OF_ONE, has_place, source_of};
use crate::noise::{Greeting, Kind, Opener, Sealer, greet};
use crate::pump::{Aside, send_all};

fn connected() -> [TcpStream; 2] {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let from = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    [from, listener.accept().unwrap().0]
}

/// Both ends of an encrypted connection: first the device, then the computer.
fn joined() -> [(TcpStream, Sealer, Opener); 2] {
    let [device, computer] = connected();
    let key = PrivateKey::generate().unwrap();
    let public = key.public();
    let answering = thread::spawn(move || {
        let greeting = Greeting::read(&computer, soon()).unwrap();
        let (claim, _) = greeting.open(&key, None).unwrap();
        let (sealer, opener) = claim.answer(&computer).unwrap();
        (computer, sealer, opener)
    });
    let own = PrivateKey::generate().unwrap();
    let (sealer, opener) = greet(&device, &own, &public, None, soon()).unwrap();
    [(device, sealer, opener), answering.join().unwrap()]
}

#[test]
fn a_changed_or_repeated_message_cannot_be_read() {
    for is_changed in [true, false] {
        let [(device, mut sealer, _), (computer, _, mut opener)] = joined();
        let [mut attacker, received] = connected();
        sealer.send(&device, Kind::Data, b"rm").unwrap();
        // The length, the kind, the data, and the tag.
        let mut message = [0; 2 + 1 + 2 + 16];
        (&computer).read_exact(&mut message).unwrap();
        if is_changed {
            message[3] ^= 1;
        } else {
            attacker.write_all(&message).unwrap();
            let (kind, bytes) = opener.receive(&received, soon()).unwrap();
            assert_eq!((kind, bytes), (Kind::Data, &b"rm"[..]));
        }
        attacker.write_all(&message).unwrap();
        let error = opener.receive(&received, soon()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
    }
}

/// What comes in between does not move the deadline.
#[test]
fn a_slow_sender_gets_no_more_time() {
    let [mut slow, stream] = connected();
    slow.write_all(&[0x11, 1, 2, 3]).unwrap();
    let deadline = Instant::now() + Duration::from_millis(50);
    let error = Greeting::read(&stream, deadline).err().unwrap();
    assert!(matches!(
        error.kind(),
        ErrorKind::TimedOut | ErrorKind::WouldBlock
    ));
    assert!(Instant::now() >= deadline);
}

#[test]
fn an_answer_of_the_computer_waits_for_the_end_of_a_line() {
    let [(device, _, mut opener), (computer, mut sealer, _)] = joined();
    let (mut daemon, from) = UnixStream::pair().unwrap();
    let (aside, in_hand) = (Aside::new().unwrap(), Mutex::default());
    let mut data = move || {
        loop {
            match opener.receive(&device, soon()).unwrap() {
                (Kind::Ping, _) => {}
                (Kind::Data, bytes) => return Some(String::from_utf8(bytes.to_vec()).unwrap()),
                _ => return None,
            }
        }
    };
    thread::scope(|scope| {
        scope.spawn(|| send_all(&from, &computer, &mut sealer, Some(&aside), &in_hand).unwrap());
        aside.add(b"first\n").unwrap();
        assert_eq!(data().unwrap(), "first\n");
        daemon.write_all(b"ha").unwrap();
        assert_eq!(data().unwrap(), "ha");
        aside.add(b"second\n").unwrap();
        daemon.write_all(b"lf\nmore\n").unwrap();
        daemon.shutdown(Shutdown::Both).unwrap();
        let rest: String = std::iter::from_fn(&mut data).collect();
        assert_eq!(rest, "lf\nsecond\nmore\n");
    });
}

/// Otherwise the other side would take a quiet connection for a dead one.
#[test]
fn a_side_with_nothing_to_send_says_that_it_is_there() {
    let [(device, _, mut opener), (computer, mut sealer, _)] = joined();
    let (daemon, from) = UnixStream::pair().unwrap();
    let in_hand = Mutex::default();
    thread::scope(|scope| {
        scope.spawn(|| send_all(&from, &computer, &mut sealer, None, &in_hand).unwrap());
        for _ in 0..3 {
            assert_eq!(opener.receive(&device, soon()).unwrap().0, Kind::Ping);
        }
        drop(daemon);
        while opener.receive(&device, soon()).unwrap().0 != Kind::End {}
    });
}

#[test]
fn two_large_answers_at_once_arrive_whole() {
    let fake = Fake::new();
    let host = fake.host();
    let computer = remote(&host);
    let read = Request::ReadText {
        project: "app".parse().unwrap(),
        task: TaskId::new(7).unwrap(),
        text: TaskText::Diff,
    };
    let read = serde_json::to_string(&read).unwrap();
    thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                let mut raw = Raw::new(&computer);
                raw.send(&read);
                for _ in 0..LARGE {
                    let Some(Response::Error { message, .. }) = raw.answer() else {
                        panic!("the answer ended too early");
                    };
                    assert_eq!(message.len(), 50_000);
                }
                assert_eq!(raw.answer(), Some(Response::Pong));
            });
        }
    });
    fake.until(|| count(&host) == 0);
}

#[test]
fn one_stranger_cannot_take_every_place() {
    let fake = Fake::new();
    let host = fake.host();
    let computer = remote(&host);
    let wait_for = |taken: usize| {
        let deadline = soon();
        while count(&host) != taken {
            assert!(
                Instant::now() < deadline,
                "{} and not {taken}",
                count(&host)
            );
            thread::yield_now();
        }
    };
    // The connection of the pairing has a place until it is closed.
    wait_for(0);
    let strangers: Vec<_> = (1..=MOST_UNKNOWN_OF_ONE)
        .map(|taken| {
            let stranger = tcp(&host);
            wait_for(taken);
            stranger
        })
        .collect();
    assert_eq!(tcp(&host).read(&mut [0]).unwrap(), 0);
    assert_eq!(count(&host), MOST_UNKNOWN_OF_ONE);
    // It has the same address here.
    assert!(computer.connect().is_err());

    drop(strangers);
    let deadline = soon();
    while computer.connect().is_err() {
        assert!(Instant::now() < deadline);
    }
}

#[test]
fn another_address_still_has_a_place() {
    let source = |address: &str| source_of(address.parse().unwrap());
    let stranger = source("192.168.1.7");
    let taken = [stranger; MOST_UNKNOWN_OF_ONE];
    let is_free = |address| has_place(taken.iter().copied(), source(address));
    assert!(!is_free("192.168.1.7") && !is_free("::ffff:192.168.1.7"));
    assert!(is_free("192.168.1.8") && is_free("::ffff:192.168.1.8"));
    assert!(!has_place(
        taken[1..].iter().copied().chain([stranger]),
        stranger
    ));
    assert!(has_place(taken[1..].iter().copied(), stranger));

    // One machine can have any address of its network, and the next network is another one.
    assert_eq!(source("2001:db8:1:2::1"), source("2001:db8:1:2:ffff::9"));
    assert_ne!(source("2001:db8:1:2::1"), source("2001:db8:1:3::1"));

    let many = (0..16).map(|last| source(&format!("10.0.0.{last}")));
    assert!(!has_place(many.clone(), stranger));
    assert!(has_place(many.take(MOST_UNKNOWN - 1), stranger));
}

/// What the app wrote before it closed can still be on its way to the computer then.
#[test]
fn an_answer_after_the_app_has_closed_does_not_end_the_connection() {
    let [(device, _, mut opener), (computer, mut sealer, _)] = joined();
    let (app, ours) = UnixStream::pair().unwrap();
    drop(app);
    for (kind, bytes) in [
        (Kind::Data, &b"late\n"[..]),
        (Kind::Data, b"too\n"),
        (Kind::End, b""),
    ] {
        sealer.send(&computer, kind, bytes).unwrap();
    }
    receive_all(&device, &ours, &mut opener).unwrap();
}

/// An app opens several at once when it starts.
#[test]
fn a_device_that_opens_many_at_once_gets_them_all() {
    let fake = Fake::new();
    let host = fake.host();
    let computer = remote(&host);
    thread::scope(|scope| {
        for _ in 0..12 {
            scope.spawn(|| drop(ready(computer.connect().unwrap())));
        }
    });
}

#[test]
fn a_device_that_is_gone_is_not_waited_for_when_the_daemon_takes_nothing() {
    let line = vec![b'x'; 4 * 1024 * 1024];
    let [mut device, computer] = connected();
    let daemon = || {
        let (daemon, from) = UnixStream::pair().unwrap();
        let look = Some(Duration::from_millis(10));
        from.set_write_timeout(look).unwrap();
        (daemon, from)
    };
    let (_daemon, from) = daemon();
    let error = write_line(&from, &computer, &line, Duration::from_millis(50)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TimedOut);

    // One that still says that it is there is waited for, past the silence.
    let (mut daemon, from) = daemon();
    let silence = Duration::from_secs(1);
    thread::scope(|scope| {
        scope.spawn(|| {
            let start = Instant::now();
            while start.elapsed() < silence + silence / 2 {
                device.write_all(&[0]).unwrap();
                thread::sleep(Duration::from_millis(20));
            }
            let mut taken = vec![0; line.len()];
            daemon.read_exact(&mut taken).unwrap();
        });
        write_line(&from, &computer, &line, silence).unwrap();
    });
}

#[test]
fn the_address_that_answers_is_kept_as_the_first() {
    let fake = Fake::new();
    let host = fake.host();
    let (key, record) = paired(&host);
    let record = ComputerRecord {
        hosts: ["127.0.0.2", "127.0.0.1"].map(str::to_owned).into(),
        ..record
    };
    let (tell, told) = mpsc::channel();
    let computer = RemoteComputer::new(key, record, move |now| tell.send(now.clone()).unwrap());
    computer.connect().unwrap();
    assert_eq!(computer.record().hosts, ["127.0.0.1", "127.0.0.2"]);
    assert_eq!(told.recv().unwrap(), computer.record());
}

/// The app for the phone is no Rust program, which would ignore the signal.
#[cfg(target_vendor = "apple")]
#[test]
fn writing_to_a_closed_stream_sends_no_signal() {
    let fake = Fake::new();
    let host = fake.host();
    let stream = remote(&host).connect().unwrap();
    assert!(rustix::net::sockopt::socket_nosigpipe(&stream).unwrap());
}
