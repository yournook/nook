use std::num::NonZeroU16;
use std::os::unix::fs::PermissionsExt as _;

use nook_test_support::TempHome;

use super::{CHUNK, Host, Recording, Response, SessionOutput, TerminalSize, channel};

fn output(len: usize) -> Response {
    Response::SessionOutput(SessionOutput {
        bytes: vec![b'x'; len],
    })
}

#[tokio::test]
async fn a_late_and_slow_client_gets_the_whole_recording() {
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
    drop(recorded);

    while let Some(part) = client.next().await.unwrap() {
        got.extend(part);
    }

    assert_eq!(got, expected);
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
