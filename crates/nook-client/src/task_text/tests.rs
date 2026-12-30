use std::io::{BufReader, Read as _, Write as _};
use std::os::unix::net::UnixStream;

use nook_protocol::protocol::{ErrorCode, Request, Response};
use nook_protocol::task::TaskId;
use nook_protocol::task_text::{TaskText, TextPiece};

use super::GoesOn;
use crate::{Connection, NotWanted, Refusal};

#[test]
fn a_reader_can_be_printed_although_it_has_a_function() {
    let goes_on = GoesOn(Box::new(|| true));
    assert_eq!(format!("{goes_on:?}"), "GoesOn");
}

/// A connection to a daemon that has sent `answers` and stopped then.
fn connection(answers: &[Response]) -> Connection {
    let (client, mut daemon) = UnixStream::pair().unwrap();
    for answer in answers {
        let line = serde_json::to_string(answer).unwrap() + "\n";
        daemon.write_all(line.as_bytes()).unwrap();
    }
    // The requests can still be written.
    daemon.shutdown(std::net::Shutdown::Write).unwrap();
    std::mem::forget(daemon);
    Connection {
        reader: BufReader::new(client),
        host: None,
        protocol: 0,
        version: String::new(),
    }
}

fn piece(text: &str, is_last: bool) -> Response {
    Response::TaskText(TextPiece {
        restarts: text == "new",
        bytes: text.into(),
        is_last,
    })
}

fn read(connection: &mut Connection) -> Result<(bool, String), String> {
    let id = TaskId::new(1).unwrap();
    let whole = connection.whole_text("app".parse().unwrap(), id, TaskText::Diff, || true);
    whole
        .map(|(restarts, bytes)| (restarts, String::from_utf8(bytes).unwrap()))
        .map_err(|error| format!("{error:#}"))
}

#[test]
fn a_text_is_put_together_and_the_connection_goes_on_after_it() {
    let mut connection = connection(&[
        piece("new", false),
        piece("", false),
        piece(" text", false),
        piece("", true),
        piece("other", true),
        Response::Pong,
    ]);

    assert_eq!(read(&mut connection), Ok((true, "new text".to_owned())));
    assert_eq!(read(&mut connection), Ok((false, "other".to_owned())));
    assert_eq!(connection.request(&Request::Ping).unwrap(), Response::Pong);
}

#[test]
fn a_text_that_breaks_off_is_an_error_and_not_a_shorter_text() {
    let failed = Response::error(ErrorCode::RequestFailed, "the disk is gone");
    let refused = read(&mut connection(std::slice::from_ref(&failed)));
    assert_eq!(refused, Err("the disk is gone".to_owned()));

    for (answers, why) in [
        (vec![piece("a", false), failed], "the disk is gone"),
        (vec![piece("a", false)], "the daemon stopped"),
    ] {
        let error = read(&mut connection(&answers)).unwrap_err();
        assert!(error.ends_with(why), "{error}");
    }
}

#[test]
fn a_refusal_is_told_from_a_lost_connection_wherever_the_text_breaks_off() {
    let failed = Response::error(ErrorCode::RequestFailed, "the disk is gone");
    for (answers, is_refusal) in [
        (vec![failed.clone()], true),
        (vec![Response::Pong], true),
        (vec![piece("a", false), failed], true),
        (vec![piece("a", false), Response::Pong], true),
        (vec![], false),
        (vec![piece("a", false)], false),
    ] {
        let id = TaskId::new(1).unwrap();
        let mut connection = connection(&answers);
        let error = connection.whole_text("app".parse().unwrap(), id, TaskText::Diff, || true);
        let error = error.unwrap_err();
        assert_eq!(Refusal::is_reason_of(&error), is_refusal, "{answers:?}");
    }

    // What a daemon of another version may say.
    let (client, mut daemon) = UnixStream::pair().unwrap();
    daemon
        .write_all(b"{\"type\":\"from_the_future\"}\n")
        .unwrap();
    let mut connection = Connection {
        reader: BufReader::new(client),
        host: None,
        protocol: 0,
        version: String::new(),
    };
    let error = connection.request(&Request::Ping).unwrap_err();
    assert!(Refusal::is_reason_of(&error), "{error:#}");
}

#[test]
fn a_text_that_is_not_wanted_anymore_ends_after_the_piece_that_came() {
    let mut connection = connection(&[piece("a", false), piece("b", false), piece("c", true)]);
    let id = TaskId::new(1).unwrap();
    let mut looks = 0;
    let whole = connection.whole_text("app".parse().unwrap(), id, TaskText::Diff, || {
        looks += 1;
        looks < 2
    });

    let error = whole.unwrap_err();
    assert!(NotWanted::is_reason_of(&error), "{error:#}");
    assert!(connection.request(&Request::Ping).is_err());
}

#[test]
fn an_answer_in_a_text_that_cannot_be_understood_is_not_taken_for_a_lost_connection() {
    let (client, mut daemon) = UnixStream::pair().unwrap();
    let first = serde_json::to_string(&piece("a", false)).unwrap();
    // What a daemon of another version may say.
    let answers = first + "\n{\"type\":\"from_the_future\"}\n";
    daemon.write_all(answers.as_bytes()).unwrap();
    let mut connection = Connection {
        reader: BufReader::new(client),
        host: None,
        protocol: 0,
        version: String::new(),
    };

    let id = TaskId::new(1).unwrap();
    let text = connection.whole_text("app".parse().unwrap(), id, TaskText::Diff, || true);

    let error = text.unwrap_err();
    assert!(Refusal::is_reason_of(&error), "{error:#}");
    assert!(
        format!("{error:#}").contains("from_the_future"),
        "{error:#}"
    );
}

#[test]
fn the_rest_of_a_text_is_not_taken_for_the_next_answer() {
    let mut connection = connection(&[piece("a", false), piece("b", true), Response::Pong]);
    let id = TaskId::new(1).unwrap();
    let text = connection.read_text("app".parse().unwrap(), id, TaskText::Diff);
    let mut text = text.unwrap();
    text.read_exact(&mut [0]).unwrap();
    assert_eq!(text.read, 1);
    drop(text);

    assert!(connection.request(&Request::Ping).is_err());
}
