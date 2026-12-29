use std::fs;
use std::sync::Arc;
use std::time::Duration;

use nook_test_support::{TempHome, TestRepo};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, duplex};
use tokio::time::timeout;

use super::{Closed, Line, read_line, serve};
use crate::conflicts::FoundConflicts;
use crate::disk_use::WorktreesDisk;
use crate::engine::Engine;
use crate::paths::NookDir;
use crate::peer::Peer;
use crate::project::ProjectName;
use crate::protocol::{ErrorCode, MAX_LINE_BYTES, PROTOCOL_VERSION, Request, Response, Snapshot};
use crate::scheduler::Scheduler;
use crate::store::EventStore;
use crate::store::fixture::created;
use crate::task_text::TaskText;

async fn read_all(input: Vec<u8>) -> Vec<(Line, Vec<u8>)> {
    let mut reader = BufReader::new(input.as_slice());
    let mut buf = Vec::new();
    let mut lines = Vec::new();
    loop {
        let line = read_line(&mut reader, &mut buf).await.unwrap();
        lines.push((line, buf.clone()));
        if line == Line::Eof {
            return lines;
        }
    }
}

#[tokio::test]
async fn lines_are_split_at_newlines() {
    let lines = read_all(b"one\ntwo\n\nlast".to_vec()).await;

    assert_eq!(
        lines,
        [
            (Line::Complete, b"one".to_vec()),
            (Line::Complete, b"two".to_vec()),
            (Line::Complete, Vec::new()),
            (Line::Eof, b"last".to_vec()),
        ]
    );
}

#[tokio::test]
async fn a_line_of_exactly_the_limit_is_complete() {
    let mut input = vec![b'a'; MAX_LINE_BYTES];
    input.extend_from_slice(b"\nnext\n");

    let lines = read_all(input).await;

    assert_eq!(lines[0].0, Line::Complete);
    assert_eq!(lines[0].1.len(), MAX_LINE_BYTES);
    assert_eq!(lines[1], (Line::Complete, b"next".to_vec()));
}

#[tokio::test]
async fn a_line_over_the_limit_is_discarded_and_the_next_line_is_read() {
    let mut input = vec![b'a'; MAX_LINE_BYTES + 1];
    input.extend_from_slice(&vec![b'b'; 3 * MAX_LINE_BYTES]);
    input.extend_from_slice(b"\nnext\n");

    let lines = read_all(input).await;

    assert_eq!(lines[0].0, Line::TooLong);
    assert!(
        lines[0].1.len() <= MAX_LINE_BYTES + 1,
        "the reader must not buffer the whole line"
    );
    assert_eq!(lines[1], (Line::Complete, b"next".to_vec()));
    assert_eq!(lines[2].0, Line::Eof);
}

#[tokio::test]
async fn an_overlong_line_that_ends_the_input_ends_the_connection() {
    let lines = read_all(vec![b'a'; MAX_LINE_BYTES + 10]).await;

    assert_eq!(lines[0].0, Line::TooLong);
    assert_eq!(lines[1].0, Line::Eof);
}

/// Writes `input` to a connection served by the engine, closes it, and
/// returns the response lines.
async fn exchange(input: Vec<u8>) -> Vec<Response> {
    exchange_until_closed(input).await.0
}

/// Like [`exchange`], and also returns why the connection ended.
async fn exchange_until_closed(input: Vec<u8>) -> (Vec<Response>, Closed) {
    let (client, server) = duplex(64 * 1024);
    let engine = Engine::idle();
    let serving = serve(server, Peer::own(), &engine);
    let talking = async {
        let (read, mut write) = tokio::io::split(client);
        let writing = async {
            write.write_all(&input).await.unwrap();
            write.shutdown().await.unwrap();
        };
        let reading = async {
            let mut out = String::new();
            BufReader::new(read).read_to_string(&mut out).await.unwrap();
            out
        };
        tokio::join!(writing, reading).1
    };
    let (result, out) = tokio::join!(serving, talking);
    let responses = out
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (responses, result.unwrap())
}

fn code(response: &Response) -> &ErrorCode {
    let Response::Error { code, .. } = response else {
        panic!("expected an error, got {response:?}");
    };
    code
}

#[tokio::test]
async fn every_line_gets_one_response_and_errors_keep_the_connection_open() {
    let mut input = Vec::new();
    input.extend_from_slice(b"not json\n");
    input.extend_from_slice(b"{\"type\":\"ping\"}\n");
    input.extend_from_slice(&vec![b'a'; MAX_LINE_BYTES + 1]);
    input.push(b'\n');
    input.extend_from_slice(
        format!("{{\"type\":\"hello\",\"protocol\":{PROTOCOL_VERSION}}}\n").as_bytes(),
    );
    input.extend_from_slice(b"{\"type\":\"ping\"}\n");

    let responses = exchange(input).await;

    assert_eq!(responses.len(), 5, "{responses:?}");
    assert_eq!(code(&responses[0]), &ErrorCode::InvalidJson);
    assert_eq!(code(&responses[1]), &ErrorCode::HandshakeRequired);
    assert_eq!(code(&responses[2]), &ErrorCode::LineTooLong);
    assert!(matches!(responses[3], Response::Welcome { .. }));
    assert_eq!(responses[4], Response::Pong);
}

#[tokio::test]
async fn the_connection_ends_when_the_client_closes_it() {
    assert_eq!(exchange(Vec::new()).await, []);
}

#[tokio::test]
async fn the_connection_ends_right_after_a_mismatch_that_stops_the_daemon() {
    let mut input = Vec::new();
    input.extend_from_slice(
        format!(
            "{{\"type\":\"hello\",\"protocol\":{}}}\n",
            PROTOCOL_VERSION + 1
        )
        .as_bytes(),
    );
    input.extend_from_slice(b"{\"type\":\"ping\"}\n");

    let (responses, closed) = exchange_until_closed(input).await;

    assert_eq!(closed, Closed::ToStopDaemon);
    assert_eq!(responses.len(), 1, "{responses:?}");
    assert_eq!(
        code(&responses[0]),
        &ErrorCode::VersionMismatch {
            daemon_protocol: PROTOCOL_VERSION,
            client_protocol: PROTOCOL_VERSION + 1,
            active_tasks: 0,
        }
    );
}

#[tokio::test]
async fn a_client_that_closes_the_connection_ends_it_by_the_client() {
    let (_, closed) = exchange_until_closed(Vec::new()).await;

    assert_eq!(closed, Closed::ByClient);
}

#[tokio::test]
async fn a_subscription_before_the_handshake_is_refused_and_the_connection_goes_on() {
    let input = format!(
        "{{\"type\":\"subscribe\",\"project\":\"app\"}}\n\
         {{\"type\":\"hello\",\"protocol\":{PROTOCOL_VERSION}}}\n\
         {{\"type\":\"ping\"}}\n"
    );

    let (responses, closed) = exchange_until_closed(input.into_bytes()).await;

    assert_eq!(closed, Closed::ByClient);
    assert_eq!(responses.len(), 3, "{responses:?}");
    assert_eq!(code(&responses[0]), &ErrorCode::HandshakeRequired);
    assert!(matches!(responses[1], Response::Welcome { .. }));
    assert_eq!(responses[2], Response::Pong);
}

#[tokio::test]
async fn a_refused_subscription_is_an_error_and_the_connection_goes_on() {
    let input = format!(
        "{{\"type\":\"hello\",\"protocol\":{PROTOCOL_VERSION}}}\n\
         {{\"type\":\"subscribe\",\"project\":\"nope\"}}\n\
         {{\"type\":\"ping\"}}\n"
    );

    let (responses, closed) = exchange_until_closed(input.into_bytes()).await;

    assert_eq!(closed, Closed::ByClient);
    assert_eq!(responses.len(), 3, "{responses:?}");
    assert_eq!(code(&responses[1]), &ErrorCode::RequestFailed);
    assert_eq!(responses[2], Response::Pong);
}

#[tokio::test]
async fn a_client_that_closes_while_subscribed_ends_the_connection_by_the_client() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let nook = NookDir::new(home.nook_dir());
    home.register_project("app", repo.path());
    let scheduler = Scheduler::new(
        nook,
        Arc::default(),
        std::iter::empty::<(&str, &str)>().collect(),
    );
    let engine = Engine::new(scheduler);
    let (client, server) = duplex(64 * 1024);
    let serving = serve(server, Peer::own(), &engine);
    let talking = async {
        let (read, mut write) = tokio::io::split(client);
        let mut lines = BufReader::new(read).lines();
        write
            .write_all(
                format!(
                    "{{\"type\":\"hello\",\"protocol\":{PROTOCOL_VERSION}}}\n\
                     {{\"type\":\"subscribe\",\"project\":\"app\"}}\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        // The welcome, the snapshot, the slots, that neither the project nor its automatic retries
        // are stopped, that its issues are not read, that its tasks do not wait for room, that no
        // rule is put off, that each merged task is closed, that nobody has looked for conflicts, and
        // that it has no worktrees. Then the subscription waits for an event that never comes.
        let mut responses = Vec::new();
        for _ in 0..11 {
            let line = lines.next_line().await.unwrap().unwrap();
            responses.push(serde_json::from_str::<Response>(&line).unwrap());
        }
        assert!(matches!(responses[0], Response::Welcome { .. }));
        assert!(matches!(
            responses[1],
            Response::Snapshot(Snapshot { seq: 0, .. })
        ));
        assert!(matches!(responses[2], Response::Slots(_)));
        assert_eq!(responses[3], Response::ProjectStop { stop: None });
        assert_eq!(responses[4], Response::RetryStop { stop: None });
        assert_eq!(responses[5], Response::IssueSync { issues: None });
        assert_eq!(responses[6], Response::NoRoom { no_room: None });
        assert_eq!(responses[7], Response::RulesPutOff { tasks: Vec::new() });
        assert_eq!(responses[8], Response::TasksNotClosed { tasks: Vec::new() });
        let found = FoundConflicts::default();
        assert_eq!(responses[9], Response::Conflicts(found));
        assert_eq!(
            responses[10],
            Response::WorktreesDisk(WorktreesDisk::default())
        );
        // A daemon that starts again does not wait for the end of a subscription.
        engine.all_answered().await;
        write.shutdown().await.unwrap();
    };

    let both = Box::pin(async { tokio::join!(serving, talking) });
    let (closed, ()) = timeout(Duration::from_secs(30), both)
        .await
        .expect("the connection should end when the client closes it");

    assert_eq!(closed.unwrap(), Closed::ByClient);
}

#[tokio::test]
async fn a_text_comes_in_pieces_as_they_are_taken_and_the_connection_goes_on() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let nook = NookDir::new(home.nook_dir());
    let project: ProjectName = "app".parse().unwrap();
    home.register_project("app", repo.path());
    let mut store = EventStore::create(&nook, &project).unwrap();
    let task = store.create_task(|_| created("nook/1")).unwrap().id;
    let diff = nook.task_diff(&project, task);
    fs::create_dir_all(diff.parent().unwrap()).unwrap();
    fs::write(&diff, vec![b'x'; 3 * 256 * 1024]).unwrap();
    let environment = std::iter::empty::<(&str, &str)>().collect();
    let engine = Engine::new(Scheduler::new(nook, Arc::default(), environment));
    // Smaller than a piece, so the daemon cannot write one that the client has not taken.
    let (client, server) = duplex(1024);
    let talking = async {
        let (read, mut write) = tokio::io::split(client);
        let mut lines = BufReader::new(read).lines();
        let mut send = async |request: Request| {
            let line = serde_json::to_string(&request).unwrap() + "\n";
            write.write_all(line.as_bytes()).await.unwrap();
        };
        let mut next = async || {
            let line = lines.next_line().await.unwrap().unwrap();
            serde_json::from_str::<Response>(&line).unwrap()
        };
        let read = |text| Request::ReadText {
            project: project.clone(),
            task,
            text,
        };
        send(Request::Hello {
            protocol: PROTOCOL_VERSION,
        })
        .await;
        next().await;

        send(read(TaskText::Diff)).await;
        let mut lengths = Vec::new();
        loop {
            let Response::TaskText(piece) = next().await else {
                panic!("it is no piece of a text");
            };
            lengths.push(piece.bytes.len());
            if lengths.len() == 1 {
                // A daemon that starts again does not wait for a client that reads slowly.
                engine.all_answered().await;
            }
            if piece.is_last {
                break;
            }
        }
        assert_eq!(lengths, [256 * 1024, 256 * 1024, 256 * 1024, 0]);

        let path = "a.txt".to_owned();
        send(read(TaskText::File { path })).await;
        assert_eq!(code(&next().await), &ErrorCode::RequestFailed);
        send(Request::Ping).await;
        assert_eq!(next().await, Response::Pong);
    };

    timeout(Duration::from_secs(30), async {
        tokio::select! {
            closed = serve(server, Peer::own(), &engine) => panic!("it ended: {closed:?}"),
            () = talking => {}
        }
    })
    .await
    .expect("the daemon should answer");
}

#[tokio::test]
async fn a_subscription_that_cannot_read_an_event_ends_with_one_error() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let nook = NookDir::new(home.nook_dir());
    let project = "app".parse().unwrap();
    home.register_project("app", repo.path());
    drop(EventStore::create(&nook, &project).unwrap());
    rusqlite::Connection::open(nook.database(&project))
        .unwrap()
        .execute(
            "INSERT INTO events (task_id, kind, data, recorded_at) \
             VALUES (1, 'from_the_future', '{}', 0)",
            [],
        )
        .unwrap();
    let engine = Engine::new(Scheduler::new(
        nook,
        Arc::default(),
        std::iter::empty::<(&str, &str)>().collect(),
    ));
    let (mut client, server) = duplex(64 * 1024);
    let talking = async {
        let requests = format!(
            "{{\"type\":\"hello\",\"protocol\":{PROTOCOL_VERSION}}}\n\
             {{\"type\":\"subscribe\",\"project\":\"app\",\"after\":0}}\n"
        );
        client.write_all(requests.as_bytes()).await.unwrap();
        let mut out = String::new();
        client.read_to_string(&mut out).await.unwrap();
        out
    };

    let (closed, out) = timeout(Duration::from_secs(30), async {
        tokio::join!(serve(server, Peer::own(), &engine), talking)
    })
    .await
    .expect("the daemon should end the connection");

    assert_eq!(closed.unwrap(), Closed::SubscriptionFailed);
    let responses: Vec<Response> = out
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(responses.len(), 2, "{responses:?}");
    assert_eq!(code(&responses[1]), &ErrorCode::RequestFailed);
}
