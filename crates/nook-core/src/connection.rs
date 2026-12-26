//! One client connection: read a line, answer it, repeat. A subscription or a
//! session ends that, because it takes over the connection: a subscription only
//! sends, and a session sends and receives at the same time.
//!
//! Lines are read with a size limit. A line over the limit is never buffered
//! whole: the reader keeps the first bytes, throws the rest away up to the
//! next newline, and reports the overflow, so a client cannot make the daemon
//! allocate without bound.

use std::future::pending;
use std::io;
use std::pin::pin;

use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, copy, sink,
    split,
};
use tokio::task::spawn_blocking;

use crate::account::sign_in::{NotAdded, SigningIn};
use crate::engine::Engine;
use crate::error::describe;
use crate::peer::Peer;
use crate::protocol::{ErrorCode, MAX_LINE_BYTES, Reply, Response, Session, SessionInput};
use crate::scheduler::ProjectsWatcher;
use crate::subscription::Subscription;
use crate::task_text::Text;
use crate::terminal::Attachment;
use crate::trial::Watched;
use crate::usage::Watcher;

/// The result of reading one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Line {
    /// A line of at most [`MAX_LINE_BYTES`] bytes is in the buffer, without
    /// its newline.
    Complete,
    /// The line was longer than [`MAX_LINE_BYTES`]. Its rest is discarded, and
    /// the next read starts at the following line.
    TooLong,
    /// The peer closed the connection. A final line without a newline is
    /// dropped: it is not a complete message.
    Eof,
}

/// Reads the next line into `buf`, replacing its content.
///
/// Reads at most [`MAX_LINE_BYTES`] + 1 bytes: the newline of a line of the
/// longest allowed size, or one byte too many.
pub(crate) async fn read_line<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    buf: &mut Vec<u8>,
) -> io::Result<Line> {
    buf.clear();
    let limit = (MAX_LINE_BYTES + 1) as u64;
    reader.take(limit).read_until(b'\n', buf).await?;
    if buf.last() == Some(&b'\n') {
        buf.pop();
        Ok(Line::Complete)
    } else if buf.len() > MAX_LINE_BYTES {
        discard_rest_of_line(reader).await?;
        Ok(Line::TooLong)
    } else {
        Ok(Line::Eof)
    }
}

/// Consumes input up to and including the next newline, or to the end of the
/// input, without collecting it.
async fn discard_rest_of_line<R: AsyncRead + Unpin>(reader: &mut BufReader<R>) -> io::Result<()> {
    loop {
        let chunk = reader.fill_buf().await?;
        if chunk.is_empty() {
            return Ok(());
        }
        if let Some(newline) = chunk.iter().position(|&byte| byte == b'\n') {
            reader.consume(newline + 1);
            return Ok(());
        }
        let len = chunk.len();
        reader.consume(len);
    }
}

/// Why a connection ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Closed {
    /// The client closed the connection.
    ByClient,
    /// The daemon sent a response for which
    /// [`Response::stops_the_daemon`] holds, so the daemon stops.
    ToStopDaemon,
    /// A subscription could not read the event store. The daemon sent the
    /// error and ended the connection.
    SubscriptionFailed,
    /// The session or the sign-in that the client was attached to has ended.
    SessionEnded,
    /// The trial that the client started is over, also if the client stopped it.
    TrialOver,
}

/// Serves one connection of `peer` until the client closes it: each line gets one
/// response line. Errors in a request are answered and never end the
/// connection, except a version mismatch that stops the daemon: the response
/// is written first, then the connection ends.
///
/// A subscription takes over the connection. From then on the daemon only
/// writes the messages of the subscription, and reads input only to notice
/// that the client closed the connection. It ends the connection with an error
/// when the subscription cannot read the event store.
///
/// A session takes over the connection too, until it ends or the client closes the
/// connection. So does a sign-in, and a trial, which goes on sending while it stops.
///
/// # Errors
///
/// Returns the I/O error of reading from or writing to `stream`, and an error for a
/// line that is not valid for a session.
pub(crate) async fn serve<S: AsyncRead + AsyncWrite>(
    stream: S,
    peer: Peer,
    engine: &Engine,
) -> io::Result<Closed> {
    let (reader, mut writer) = split(stream);
    let mut reader = BufReader::new(reader);
    let mut session = Session::new();
    let mut buf = Vec::new();
    loop {
        let line = read_line(&mut reader, &mut buf).await?;
        // A daemon that starts again waits for the answer, but not for what takes over, nor
        // for a text, which a pager can leave unread for hours.
        let answering = engine.begin_answer();
        let reply = match line {
            Line::Eof => return Ok(Closed::ByClient),
            Line::TooLong => Reply::One(Response::line_too_long()),
            Line::Complete => session.handle_line(engine, peer, &buf).await,
        };
        if !matches!(reply, Reply::One(_)) {
            drop(answering);
        }
        let response = match reply {
            Reply::One(response) => response,
            Reply::Text(text) => {
                send_text(&mut writer, text).await?;
                continue;
            }
            Reply::Subscription(subscription) => {
                return follow(&mut reader, &mut writer, subscription).await;
            }
            Reply::Usage(watcher) => {
                return show_each(&mut reader, &mut writer, Changing::Usage(watcher)).await;
            }
            Reply::Projects(watcher) => {
                return show_each(&mut reader, &mut writer, Changing::Projects(watcher)).await;
            }
            Reply::Session(attachment) => {
                let last = async { Response::SessionEnded };
                return converse(&mut reader, &mut writer, attachment, last).await;
            }
            Reply::SignIn(SigningIn {
                attachment,
                outcome,
            }) => {
                let last = async {
                    match outcome.added().await {
                        Ok(account) => Response::AccountAdded(account),
                        Err(NotAdded { error, says_why }) => {
                            let code = if says_why {
                                ErrorCode::SignInFailed
                            } else {
                                ErrorCode::RequestFailed
                            };
                            Response::error(code, describe(&error))
                        }
                    }
                };
                return converse(&mut reader, &mut writer, attachment, last).await;
            }
            Reply::Trial(trial) => return show_trial(&mut reader, &mut writer, trial).await,
        };
        write_all(&mut writer, std::slice::from_ref(&response)).await?;
        if response.stops_the_daemon() {
            return Ok(Closed::ToStopDaemon);
        }
    }
}

/// Writes the pieces of `text`, and reads each one only when the client has taken the last.
async fn send_text<W: AsyncWrite + Unpin>(writer: &mut W, mut text: Text) -> io::Result<()> {
    loop {
        let reading = spawn_blocking(move || (text.next(), text));
        let ((piece, is_last), rest) = reading.await.map_err(io::Error::other)?;
        write_all(writer, &[piece]).await?;
        if is_last {
            return Ok(());
        }
        text = rest;
    }
}

/// Writes the messages of `subscription` until the client closes the
/// connection, which is noticed by reading what it sends and ignoring it, or
/// until the subscription fails.
async fn follow<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
    mut subscription: Subscription,
) -> io::Result<Closed> {
    let sending = async {
        loop {
            match subscription.next().await {
                Ok(messages) => write_all(writer, &messages).await?,
                Err(error) => {
                    let failed = Response::error(ErrorCode::RequestFailed, describe(&error));
                    write_all(writer, &[failed]).await?;
                    return Ok(Closed::SubscriptionFailed);
                }
            }
        }
    };
    let mut discard = sink();
    tokio::select! {
        closed = sending => closed,
        // Ends with the input, or with an error on it, either way the client
        // is gone.
        _ = copy(reader, &mut discard) => Ok(Closed::ByClient),
    }
}

/// Something that a client follows as a whole, not by its events.
enum Changing {
    Usage(Watcher),
    Projects(ProjectsWatcher),
}

impl Changing {
    /// How it is now, and then each time that it has changed.
    async fn next(&mut self) -> Response {
        match self {
            Self::Usage(watcher) => {
                let (usages, accounts) = watcher.next().await;
                Response::Usage { usages, accounts }
            }
            Self::Projects(watcher) => Response::Projects(watcher.next().await),
        }
    }
}

/// Writes `what` whenever it changes, until the client closes the connection.
async fn show_each<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
    mut what: Changing,
) -> io::Result<Closed> {
    let sending = async {
        loop {
            let message = what.next().await;
            write_all(writer, &[message]).await?;
        }
    };
    let mut discard = sink();
    tokio::select! {
        closed = sending => closed,
        _ = copy(reader, &mut discard) => Ok(Closed::ByClient),
    }
}

/// Sends what the agent prints and passes on what the client types, until the
/// session ends, which the message `last` says, or the client closes the connection.
async fn converse<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    reader: &mut BufReader<R>,
    writer: &mut W,
    mut attachment: Attachment,
    last: impl Future<Output = Response>,
) -> io::Result<Closed> {
    let keyboard = attachment.keyboard.clone();
    let showing = async {
        while let Some(part) = attachment.next().await? {
            if writer.write_all(&part).await.is_err() {
                // The client is gone, but what it typed last may not be read yet.
                pending::<()>().await;
            }
        }
        write_all(writer, &[last.await]).await?;
        Ok(Closed::SessionEnded)
    };
    let typing = async {
        let mut line = Vec::new();
        loop {
            match read_line(reader, &mut line).await? {
                Line::Eof => return Ok(Closed::ByClient),
                Line::TooLong => return Err(io::ErrorKind::InvalidData.into()),
                Line::Complete => {}
            }
            match serde_json::from_slice(&line)? {
                SessionInput::Input { bytes } => keyboard.send(bytes).await,
                SessionInput::Resize(size) => keyboard.resize(size),
            }
        }
    };
    tokio::select! {
        closed = showing => closed,
        closed = typing => closed,
    }
}

/// Writes the messages of `trial` to its end. Stops it when the input ends, and also if the
/// client is gone, because a failed write drops it.
async fn show_trial<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
    mut trial: Watched,
) -> io::Result<Closed> {
    let mut discard = sink();
    let mut input = pin!(copy(reader, &mut discard));
    let mut is_open = true;
    loop {
        tokio::select! {
            message = trial.next() => match message {
                Some(message) => write_all(writer, &[message]).await?,
                None => return Ok(Closed::TrialOver),
            },
            _ = &mut input, if is_open => {
                is_open = false;
                trial.stop();
            }
        }
    }
}

/// Writes each message as a line, with one write for all of them.
async fn write_all<W: AsyncWrite + Unpin>(writer: &mut W, messages: &[Response]) -> io::Result<()> {
    let mut out = Vec::new();
    for message in messages {
        serde_json::to_writer(&mut out, message).map_err(io::Error::other)?;
        out.push(b'\n');
    }
    writer.write_all(&out).await
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::time::Duration;

    use nook_test_support::{TempHome, TestRepo};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, duplex};
    use tokio::time::timeout;

    use super::{Closed, Line, read_line, serve};
    use crate::disk_use::WorktreesDisk;
    use crate::engine::Engine;
    use crate::paths::NookDir;
    use crate::peer::Peer;
    use crate::project::ProjectName;
    use crate::protocol::{
        ErrorCode, MAX_LINE_BYTES, PROTOCOL_VERSION, Request, Response, Snapshot,
    };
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
            // The welcome, the snapshot, the slots, that the project is not stopped, that its
            // issues are not read, that its tasks do not wait for room, and that it has no
            // worktrees. Then the subscription waits for an event that never comes.
            let mut responses = Vec::new();
            for _ in 0..7 {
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
            assert_eq!(responses[4], Response::IssueSync { issues: None });
            assert_eq!(responses[5], Response::NoRoom { no_room: None });
            assert_eq!(
                responses[6],
                Response::WorktreesDisk(WorktreesDisk::default())
            );
            // A daemon that starts again does not wait for the end of a subscription.
            engine.all_answered().await;
            write.shutdown().await.unwrap();
        };

        let (closed, ()) = timeout(Duration::from_secs(30), async {
            tokio::join!(serving, talking)
        })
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
        let mut store = EventStore::open(&nook, &project).unwrap();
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
        drop(EventStore::open(&nook, &project).unwrap());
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
}
