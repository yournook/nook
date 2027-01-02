use std::num::NonZeroU16;
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use nook_test_support::TempHome;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use tokio::time::{Instant, timeout};

use super::{
    Attachment, CHUNK, ENTER_AFTER, Host, Recording, Response, Screen, SessionOutput, Terminal,
    TerminalSize, channel,
};
use crate::system::error::describe;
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
    let mut recording = Recording::create(&dir.path().join("recording"), u64::MAX).unwrap();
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
    let (_program, mut screen) = host.open(dir.path(), Some(log)).unwrap();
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

/// The daemon keeps every cell of a shell, and everybody can send a size.
#[tokio::test]
async fn a_size_that_no_screen_has_is_cut() {
    let size = |rows, cols| TerminalSize {
        rows: NonZeroU16::new(rows).unwrap(),
        cols: NonZeroU16::new(cols).unwrap(),
    };
    let (host, terminal) = channel();
    let now = || *host.size.borrow();
    let client = terminal.attach(size(u16::MAX, 80));
    assert_eq!(now(), size(1000, 80));
    client.keyboard.resize(size(24, u16::MAX));
    assert_eq!(now(), size(24, 2000));
    client.keyboard.resize(size(1000, 2000));
    assert_eq!(now(), size(1000, 2000));
}

/// Otherwise what a link names would keep everything that a shell prints.
#[test]
fn a_recording_is_a_new_file_also_if_its_name_is_in_use() {
    let dir = TempHome::new();
    let (path, elsewhere) = (dir.path().join("recording"), dir.path().join("elsewhere"));
    std::fs::write(&elsewhere, "mine").unwrap();
    std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
    let (host, _terminal) = channel();

    let mut recording = Recording::create(&path, u64::MAX).unwrap();
    recording.append(&output(1), &host.recorded).unwrap();

    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "mine");
    assert!(std::fs::symlink_metadata(&path).is_err());
    Recording::create(&dir.path().join("missing/recording"), 1).unwrap_err();
}

/// And not that the file exists, which helps nobody.
#[test]
fn a_recording_says_why_what_has_its_name_stays() {
    let dir = TempHome::new();
    let path = dir.path().join("recording");
    std::fs::create_dir(&path).unwrap();
    let why = std::fs::remove_file(&path).unwrap_err().to_string();

    let error = Recording::create(&path, 1).unwrap_err();

    assert!(describe(&error).contains(&why), "{}", describe(&error));
}

#[test]
fn a_recording_over_the_limit_is_an_error() {
    let dir = TempHome::new();
    let (host, _terminal) = channel();
    let mut recording = Recording::create(&dir.path().join("recording"), 100).unwrap();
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

/// Prints like a program in the terminal, with `parts` that the recording gets one by one.
fn prints(screen: &mut Screen<'_>, parts: impl Iterator<Item = String>) {
    for part in parts {
        let bytes = part.as_bytes();
        screen.buffer[..bytes.len()].copy_from_slice(bytes);
        screen.record_output(bytes.len()).unwrap();
    }
}

/// What a client shows, which has all messages that are there.
struct Shown {
    attachment: Attachment,
    left: Vec<u8>,
    parser: vt100::Parser,
    caught_up: usize,
}

impl Shown {
    fn new(terminal: &Terminal) -> Self {
        let TerminalSize { rows, cols } = TerminalSize::DEFAULT;
        Self {
            attachment: terminal.attach(TerminalSize::DEFAULT),
            left: Vec::new(),
            parser: vt100::Parser::new(rows, cols, 0),
            caught_up: 0,
        }
    }

    async fn reads_one_part(&mut self) -> bool {
        let next = timeout(Duration::ZERO, self.attachment.next()).await;
        let Ok(part) = next else {
            return false;
        };
        self.left.extend(part.unwrap().unwrap());
        while let Some(end) = self.left.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = self.left.drain(..=end).collect();
            match serde_json::from_slice(&line).expect("no message is cut or mixed") {
                Response::SessionOutput(SessionOutput { bytes }) => self.parser.process(&bytes),
                Response::SessionResized(_) => {}
                Response::SessionCaughtUp => self.caught_up += 1,
                other => panic!("{other:?}"),
            }
        }
        true
    }

    async fn reads_all(&mut self) -> String {
        while self.reads_one_part().await {}
        assert_eq!(self.left.len(), 0);
        assert_eq!(self.caught_up, 1);
        self.parser.screen().state_formatted()
    }
}

#[tokio::test(start_paused = true)]
async fn a_recording_that_begins_anew_shows_every_client_the_same_screen() {
    let dir = TempHome::new();
    let path = dir.path().join("recording");
    let (mut host, terminal) = channel();
    let (_program, mut screen) = host.open_with(&path, None, Some(10_000)).unwrap();
    let mut early = Shown::new(&terminal);
    let mut slow = Shown::new(&terminal);
    let line = |number| format!("\x1b[3{}mline {number} 日本語\x1b[m\r\n", number % 8);
    let mut printed = String::new();
    let mut is_slow_in_a_message = false;
    for number in 0..3000 {
        printed += &line(number);
        prints(&mut screen, std::iter::once(line(number)));
        if number % 7 == 0 {
            early.reads_all().await;
        }
        if number % 500 == 0 {
            slow.reads_one_part().await;
            is_slow_in_a_message |= !slow.left.is_empty();
        }
    }
    let number = terminal.recorded.borrow().number;
    assert!(number > 2, "{number}");
    assert!(is_slow_in_a_message);

    let TerminalSize { rows, cols } = TerminalSize::DEFAULT;
    let mut whole = vt100::Parser::new(rows, cols, 0);
    whole.process(printed.as_bytes());
    let whole = whole.screen().state_formatted();
    assert_eq!(early.reads_all().await, whole);
    assert_eq!(slow.reads_all().await, whole);
    assert_eq!(Shown::new(&terminal).reads_all().await, whole);
    let size = terminal.recorded.borrow().len;
    assert!(size < 200_000, "{size}");
    assert!(!path.exists());
}

#[tokio::test(start_paused = true)]
async fn a_recording_that_cannot_be_written_begins_anew_once_it_can() {
    let dir = TempHome::new();
    let path = dir.path().join("recording");
    let (mut host, terminal) = channel();
    let (_program, mut screen) = host.open_with(&path, None, Some(10_000)).unwrap();
    let mut client = Shown::new(&terminal);
    client.reads_one_part().await;
    std::fs::create_dir(&path).unwrap();
    // As with a full disk.
    screen.recording.as_mut().unwrap().limit = 0;

    prints(&mut screen, std::iter::once("lost ".to_owned()));
    std::fs::remove_dir(&path).unwrap();
    prints(&mut screen, std::iter::once("too soon ".to_owned()));
    assert!(screen.recording.is_none());
    tokio::time::advance(super::TRY_AGAIN).await;
    prints(&mut screen, std::iter::once("back".to_owned()));

    client.reads_all().await;
    let shown = client.parser.screen().contents();
    assert_eq!(shown, "lost too soon back");
}

#[test]
fn a_recording_can_have_exactly_the_limit() {
    let dir = TempHome::new();
    let (host, _terminal) = channel();
    let size = serde_json::to_vec(&output(1)).unwrap().len() as u64 + 1;
    let mut recording = Recording::create(&dir.path().join("recording"), 2 * size).unwrap();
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
    let (agent, screen) = host.open(dir.path(), Some(log)).unwrap();
    rustix::io::write(&agent, b"bye").unwrap();
    // The system passes it on a moment later.
    let mut arrives = [PollFd::new(&screen.pty, PollFlags::IN)];
    let limit = Timespec::try_from(Duration::from_secs(60)).unwrap();
    assert_eq!(poll(&mut arrives, Some(&limit)).unwrap(), 1);

    screen.finish().unwrap();

    assert_eq!(std::fs::read_to_string(path).unwrap(), "bye");
}
