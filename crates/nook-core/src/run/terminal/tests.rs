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
