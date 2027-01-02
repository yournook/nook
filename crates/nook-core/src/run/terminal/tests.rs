use std::num::NonZeroU16;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use nook_test_support::TempHome;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::termios::{OptionalActions, tcgetattr, tcsetattr};
use tokio::time::{Instant, timeout};

use super::{
    BREAKS, CHUNK, ENTER_AFTER, Host, LOOK_AGAIN, READ_WITHIN, Recording, Response, Screen,
    SessionOutput, SessionPlace, Terminal, TerminalSize, WAITING_INPUT, channel, unread,
};
use crate::system::environment::Environment;
use crate::system::private;

fn output(len: usize) -> Response {
    Response::SessionOutput(SessionOutput {
        bytes: vec![b'x'; len],
    })
}

#[tokio::test]
async fn a_client_that_comes_back_gets_only_what_is_new() {
    let dir = TempHome::new();
    let (Host { recorded, talk, .. }, terminal) = channel();
    let mut recording = Recording::create(dir.path(), u64::MAX).unwrap();
    recording.append(&output(1), &recorded).unwrap();
    let first = recording.len;
    recording.append(&output(2), &recorded).unwrap();
    let comes = async |from: &Terminal, known: &str, at: u64| {
        let place = SessionPlace {
            recording: known.to_owned(),
            at,
        };
        let mut client = from.attach(TerminalSize::DEFAULT).from(Some(place));
        let found = client.next().await.unwrap().unwrap();
        let Response::SessionFound { place, has_chat } = serde_json::from_slice(&found).unwrap()
        else {
            panic!("the place is not told: {}", found.escape_ascii());
        };
        assert_eq!(place.recording, *terminal.recording);
        let mut got = Vec::new();
        while !got.ends_with(b"{\"type\":\"session_caught_up\"}\n") {
            got.extend(client.next().await.unwrap().unwrap());
        }
        (
            place.at,
            got.split(|&byte| byte == b'\n').count() - 2,
            has_chat,
        )
    };
    let known = &*terminal.recording;
    assert_eq!(comes(&terminal, known, first).await, (first, 1, false));
    let all = recording.len;
    assert_eq!(comes(&terminal, known, all).await, (all, 0, false));
    for (known, at) in [
        ("", 0),
        ("other", first),
        (known, 0),
        (known, first - 2),
        (known, all + 1),
    ] {
        assert_eq!(comes(&terminal, known, at).await, (0, 2, false), "{at}");
    }
    let claude: nook_agent::Kind = "claude-code".parse().unwrap();
    talk.begin(claude.chat(), &Environment::default());
    assert!(comes(&terminal, known, all).await.2);
}

#[tokio::test]
async fn a_late_and_slow_client_gets_the_whole_recording_and_hears_when_it_is_at_its_end() {
    let dir = TempHome::new();
    let (Host { recorded, .. }, terminal) = channel();
    let mut recording = Recording::create(dir.path(), u64::MAX).unwrap();
    let mut expected = Vec::new();
    let mut append = |message: Response| {
        recording.append(&message, &recorded).unwrap();
        serde_json::to_writer(&mut expected, &message).unwrap();
        expected.push(b'\n');
        expected.len()
    };
    append(output(1));
    let mut client = terminal.attach(TerminalSize::DEFAULT);
    let mut got = client.next().await.unwrap().unwrap();
    let long = append(output(3 * CHUNK));
    append(output(2));
    let early = client.next().await.unwrap().unwrap();
    assert_eq!(early, b"{\"type\":\"session_caught_up\"}\n");
    let mut late = terminal.attach(TerminalSize::DEFAULT);
    let mut all = Vec::new();
    while all.len() < expected.len() {
        all.extend(late.next().await.unwrap().unwrap());
    }
    assert_eq!(late.next().await.unwrap().unwrap(), early);
    // The answer to a text comes between two messages, and not inside of the long one.
    got.extend(client.next().await.unwrap().unwrap());
    client.keyboard.told.send(false).unwrap();
    drop(recorded);

    while let Some(part) = client.next().await.unwrap() {
        got.extend(part);
    }

    assert_eq!(all, expected);
    let told = b"{\"type\":\"session_submitted\",\"is_entered\":false}\n";
    expected.splice(long..long, told.iter().copied());
    assert_eq!(got, expected);
    assert!(late.next().await.unwrap().is_none());
}

/// Lets the terminal work for `time`, which passes at once if there is nothing to do.
async fn work(screen: &mut Screen<'_>, time: Duration) {
    let until = Instant::now() + time;
    while let Ok(step) = timeout(until - Instant::now(), screen.step()).await {
        step.unwrap();
    }
}

/// The end of a terminal that the program has.
pub(super) struct Program(OwnedFd);

impl Program {
    /// Linux hands over what was written a moment later, so this waits for all of it.
    fn read(&self, len: usize) -> Vec<u8> {
        let mut got = Vec::new();
        while got.len() < len {
            got.extend(self.read_some());
        }
        assert!(!self.has_input());
        got
    }

    pub(super) fn read_some(&self) -> Vec<u8> {
        let mut bytes = [0; 4096];
        let len = rustix::io::read(&self.0, &mut bytes).unwrap();
        bytes[..len].to_vec()
    }

    pub(super) fn print(&self, bytes: &[u8]) {
        assert_eq!(rustix::io::write(&self.0, bytes).unwrap(), bytes.len());
    }

    /// Waits for that without any time that passes.
    pub(super) async fn is_written(&self) {
        while !self.has_input() {
            tokio::task::yield_now().await;
        }
    }

    pub(super) fn has_input(&self) -> bool {
        unread(&self.0).unwrap() > 0
    }

    /// Lets the terminal write without any time for the program to read.
    async fn is_reached(&self, screen: &mut Screen<'_>) {
        while !self.has_input() {
            work(screen, Duration::ZERO).await;
        }
    }
}

/// The program takes each key for itself, as agents do.
pub(super) fn open<'h>(host: &'h mut Host, dir: &TempHome) -> (Program, Screen<'h>) {
    let log = std::fs::File::create(dir.path().join("log")).unwrap();
    let (_, screen) = host.open(dir.path(), log).unwrap();
    let program = Program(screen.end_of_agent.try_clone().unwrap());
    let mut modes = tcgetattr(&program.0).unwrap();
    modes.make_raw();
    tcsetattr(&program.0, OptionalActions::Now, &modes).unwrap();
    (program, screen)
}

#[tokio::test(start_paused = true)]
async fn an_enter_goes_only_some_time_after_the_program_has_read_the_text() {
    let dir = TempHome::new();
    let (mut host, terminal) = channel();
    let (program, mut screen) = open(&mut host, &dir);
    let mut client = terminal.attach(TerminalSize::DEFAULT);
    let keyboard = client.keyboard.clone();

    keyboard.submit(b"yes".to_vec()).await;
    keyboard.send(b"no".to_vec()).await;
    program.is_reached(&mut screen).await;
    work(&mut screen, READ_WITHIN / 2).await;
    assert_eq!(program.read(3), b"yes");
    work(&mut screen, ENTER_AFTER / 2).await;
    assert!(!program.has_input());
    assert!(client.submitted.try_recv().is_err());
    work(&mut screen, ENTER_AFTER).await;
    assert_eq!(program.read(3), b"\rno");
    assert_eq!(client.submitted.try_recv(), Ok(true));
}

#[tokio::test(start_paused = true)]
async fn the_enter_waits_for_all_of_a_text_that_is_longer_than_what_a_terminal_holds() {
    let dir = TempHome::new();
    let (mut host, terminal) = channel();
    let (program, mut screen) = open(&mut host, &dir);
    let client = terminal.attach(TerminalSize::DEFAULT);

    let text = b"yes ".repeat(CHUNK);
    client.keyboard.submit(text.clone()).await;
    let mut got = Vec::new();
    while got.len() <= text.len() {
        work(&mut screen, LOOK_AGAIN).await;
        while program.has_input() {
            got.extend(program.read_some());
        }
    }
    assert!(got == [&text[..], b"\r"].concat());
}

#[tokio::test(start_paused = true)]
async fn a_key_that_stops_the_agent_does_not_wait_for_a_text_that_it_does_not_read() {
    let dir = TempHome::new();
    let (mut host, terminal) = channel();
    let (program, mut screen) = open(&mut host, &dir);
    let mut client = terminal.attach(TerminalSize::DEFAULT);
    let keyboard = client.keyboard.clone();

    for stops in BREAKS {
        keyboard.submit(b"yes".to_vec()).await;
        keyboard.send(b"a".to_vec()).await;
        // It would become one with the first.
        keyboard.submit(b"no".to_vec()).await;
        program.is_reached(&mut screen).await;
        work(&mut screen, READ_WITHIN / 2).await;
        keyboard.send(stops.to_vec()).await;
        work(&mut screen, READ_WITHIN / 4).await;
        let expected = [b"yesa", stops].concat();
        assert_eq!(program.read(expected.len()), expected);
        assert_eq!(client.submitted.try_recv(), Ok(false));
        assert_eq!(client.submitted.try_recv(), Ok(false));
    }
}

#[tokio::test(start_paused = true)]
async fn a_text_that_the_program_does_not_read_gets_no_enter_and_what_comes_after_it_goes_on() {
    let dir = TempHome::new();
    let (mut host, terminal) = channel();
    let (program, mut screen) = open(&mut host, &dir);
    let mut client = terminal.attach(TerminalSize::DEFAULT);
    let keyboard = client.keyboard.clone();

    keyboard.submit(b"yes".to_vec()).await;
    keyboard.send(b"a".to_vec()).await;
    program.is_reached(&mut screen).await;
    work(&mut screen, READ_WITHIN * 9 / 10).await;
    assert!(client.submitted.try_recv().is_err());
    work(&mut screen, READ_WITHIN / 5).await;
    assert_eq!(client.submitted.try_recv(), Ok(false));
    assert_eq!(program.read(4), b"yesa");

    // Nobody who types waits either, however much it is.
    keyboard.submit(b"yes".to_vec()).await;
    program.is_reached(&mut screen).await;
    for _ in 0..3 * WAITING_INPUT {
        keyboard.send(b"a".to_vec()).await;
        work(&mut screen, Duration::ZERO).await;
    }
    assert_eq!(client.submitted.try_recv(), Ok(false));
    assert_eq!(
        program.read(3 + 3 * WAITING_INPUT)[3..],
        [b'a'; 3 * WAITING_INPUT]
    );
}

#[tokio::test]
async fn the_size_is_that_of_who_came_or_typed_last_and_goes_back_when_they_leave() {
    let size = |cols| TerminalSize {
        rows: NonZeroU16::new(40).unwrap(),
        cols: NonZeroU16::new(cols).unwrap(),
    };
    let (host, terminal) = channel();
    let cols = || host.size.borrow().cols.get();

    let mac = terminal.attach(size(120));
    let phone = terminal.attach(size(44));
    assert_eq!(cols(), 44);

    mac.keyboard.send(b"y".to_vec()).await;
    assert_eq!(cols(), 120);
    // It turned around, which counts once somebody types there.
    phone.keyboard.resize(size(90));
    assert_eq!(cols(), 120);
    phone.keyboard.send(b"n".to_vec()).await;
    assert_eq!(cols(), 90);
    phone.keyboard.resize(size(44));
    assert_eq!(cols(), 44);

    mac.keyboard.resize(size(100));
    drop(phone);
    assert_eq!(cols(), 100);
    drop(mac);
    assert_eq!(cols(), 100);
    terminal.attach(size(80));
    assert_eq!(cols(), 80);
}

#[test]
fn a_recording_over_the_limit_is_an_error() {
    let dir = TempHome::new();
    let (host, _terminal) = channel();
    let mut recording = Recording::create(dir.path(), 100).unwrap();
    recording.append(&output(1), &host.recorded).unwrap();

    let result = recording.append(&output(100), &host.recorded);

    assert_eq!(
        result.unwrap_err().to_string(),
        "the agent printed more than the 0 MiB that nook records of a session"
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    let mode = recording.file.metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_recording_can_have_exactly_the_limit() {
    let dir = TempHome::new();
    let (host, _terminal) = channel();
    let size = serde_json::to_vec(&output(1)).unwrap().len() as u64 + 1;
    let mut recording = Recording::create(dir.path(), 2 * size).unwrap();
    recording.append(&output(1), &host.recorded).unwrap();
    recording.append(&output(1), &host.recorded).unwrap();
    assert!(recording.append(&output(1), &host.recorded).is_err());
}

#[tokio::test]
async fn what_the_agent_printed_last_is_recorded_although_nobody_has_read_it_yet() {
    let dir = TempHome::new();
    let (mut host, _terminal) = channel();
    let path = dir.path().join("log");
    let log = private::file()
        .create(true)
        .append(true)
        .open(&path)
        .unwrap();
    let (agent, screen) = host.open(dir.path(), log).unwrap();
    rustix::io::write(&agent, b"bye").unwrap();
    // The system passes it on a moment later.
    let mut arrives = [PollFd::new(&screen.pty, PollFlags::IN)];
    let limit = Timespec::try_from(Duration::from_secs(60)).unwrap();
    assert_eq!(poll(&mut arrives, Some(&limit)).unwrap(), 1);

    screen.finish().unwrap();

    assert_eq!(std::fs::read_to_string(path).unwrap(), "bye");
}
