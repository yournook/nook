use std::num::NonZeroU16;
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use nook_test_support::TempHome;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use tokio::time::{Instant, timeout};

use super::{
    CHUNK, ENTER_AFTER, Host, Recording, Response, Screen, SessionOutput, TerminalSize, channel,
};
use crate::system::private;

fn output(len: usize) -> Response {
    Response::SessionOutput(SessionOutput {
        bytes: vec![b'x'; len],
    })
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
    };
    append(output(1));
    let mut client = terminal.attach(TerminalSize::DEFAULT);
    let mut got = client.next().await.unwrap().unwrap();
    append(output(3 * CHUNK));
    append(output(2));
    let early = client.next().await.unwrap().unwrap();
    assert_eq!(early, b"{\"type\":\"session_caught_up\"}\n");
    let mut late = terminal.attach(TerminalSize::DEFAULT);
    let mut all = Vec::new();
    while all.len() < expected.len() {
        all.extend(late.next().await.unwrap().unwrap());
    }
    assert_eq!(late.next().await.unwrap().unwrap(), early);
    drop(recorded);

    while let Some(part) = client.next().await.unwrap() {
        got.extend(part);
    }

    assert_eq!(got, expected);
    assert_eq!(all, got);
    assert!(late.next().await.unwrap().is_none());
}

/// Lets the terminal work for `time`, which passes at once if there is nothing to do.
async fn work(screen: &mut Screen<'_>, time: Duration) {
    let until = Instant::now() + time;
    while let Ok(step) = timeout(until - Instant::now(), screen.step()).await {
        step.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn an_enter_goes_only_some_time_after_the_program_has_read_the_text() {
    let dir = TempHome::new();
    let (mut host, terminal) = channel();
    let log = std::fs::File::create(dir.path().join("log")).unwrap();
    // The terminal hands over whole lines only, and the enter is one.
    let (_program, mut screen) = host.open(dir.path(), log).unwrap();
    let program = screen.end_of_agent.try_clone().unwrap();
    let read = || {
        let mut bytes = [0; 16];
        let len = rustix::io::read(&program, &mut bytes).unwrap();
        bytes[..len].to_vec()
    };
    let is_there = || rustix::io::ioctl_fionread(&program).unwrap() > 0;
    let keyboard = terminal.attach(TerminalSize::DEFAULT).keyboard.clone();

    keyboard.submit(b"yes\n".to_vec()).await;
    keyboard.send(b"no\n".to_vec()).await;
    work(&mut screen, Duration::from_mins(1)).await;
    assert_eq!(read(), b"yes\n");
    work(&mut screen, ENTER_AFTER / 2).await;
    assert!(!is_there());
    work(&mut screen, ENTER_AFTER).await;
    assert_eq!((read(), read()), (b"\n".to_vec(), b"no\n".to_vec()));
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
