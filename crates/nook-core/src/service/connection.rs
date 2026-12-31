//! One client connection: read a line, answer it, repeat. A subscription or a
//! session ends that, because it takes over the connection, and both sides send at the same time.
//!
//! Lines are read with a size limit. A line over the limit is never buffered
//! whole: the reader keeps the first bytes, throws the rest away up to the
//! next newline, and reports the overflow, so a client cannot make the daemon
//! allocate without bound.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::future::{pending, poll_fn};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::pin;
use std::task::Poll;

use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, copy, sink,
    split,
};
use tokio::sync::mpsc;
use tokio::task::{JoinSet, spawn_blocking};

use crate::Error;
use crate::repository::project::ProjectName;
use crate::run::account::sign_in::{NotAdded, SigningIn};
use crate::run::terminal::Attachment;
use crate::run::usage::Watcher;
use crate::service::engine::Engine;
use crate::service::peer::Peer;
use crate::service::protocol::{
    ErrorCode, MAX_LINE_BYTES, Reply, Request, Response, Session, SessionInput,
};
use crate::service::scheduler::{ProjectsWatcher, Scheduler};
use crate::service::task_text::Text;
use crate::system::error::describe;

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
    /// The session or the sign-in that the client was attached to has ended.
    SessionEnded,
}

/// Serves one connection of `peer` until the client closes it: each line gets one
/// response line. Errors in a request are answered and never end the
/// connection, except a version mismatch that stops the daemon: the response
/// is written first, then the connection ends.
///
/// A subscription takes over the connection until the client closes it. From then on the daemon
/// writes what is new, and reads only which projects the client follows.
///
/// A session takes over the connection too, until it ends or the client closes the
/// connection. So does a sign-in.
///
/// # Errors
///
/// Returns the I/O error of reading from or writing to `stream`, and an error for a
/// line that is not valid for a subscription or a session.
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
            Reply::Follow(scheduler, first) => {
                return follow(&mut reader, &mut writer, &scheduler, first).await;
            }
            Reply::Usage(watcher) => {
                return show_each(&mut reader, &mut writer, Changing::Usage(watcher)).await;
            }
            Reply::Projects(watcher) => {
                let watcher = Changing::Projects(Box::new(watcher));
                return show_each(&mut reader, &mut writer, watcher).await;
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

/// Writes what is new in the projects that the client follows until it closes the connection.
/// `request` and those that come after it say which projects these are.
///
/// Each project has a task of its own, which waits until the client has taken what the others had
/// before it. So a slow client makes the daemon keep at most one batch of each project.
async fn follow<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    reader: &mut BufReader<R>,
    writer: &mut W,
    scheduler: &Scheduler,
    mut request: Request,
) -> io::Result<Closed> {
    let (told, mut news) = mpsc::channel::<(ProjectName, Vec<Response>)>(1);
    let listening = async {
        // Dropping the set of a project ends its task.
        let mut followed = BTreeMap::<ProjectName, JoinSet<()>>::new();
        let mut line = Vec::new();
        loop {
            let (project, after) = match request {
                Request::Subscribe { project, after } => (project, Some(after)),
                Request::Unsubscribe { project } => (project, None),
                _ => return Err(io::ErrorKind::InvalidData.into()),
            };
            if let Some(mut before) = followed.remove(&project) {
                // Nothing of it may come after the first message of the next one.
                before.shutdown().await;
            }
            if let Some(after) = after {
                let mut task = JoinSet::new();
                task.spawn(tell_news(
                    scheduler.clone(),
                    project.clone(),
                    after,
                    told.clone(),
                ));
                followed.insert(project, task);
            }
            match read_line(reader, &mut line).await? {
                Line::Eof => return Ok(Closed::ByClient),
                Line::TooLong => return Err(io::ErrorKind::InvalidData.into()),
                Line::Complete => request = serde_json::from_slice(&line)?,
            }
        }
    };
    let sending = async {
        while let Some((project, messages)) = news.recv().await {
            let followed = messages.into_iter().map(|news| Response::Followed {
                project: project.clone(),
                news: Box::new(news),
            });
            write_all(writer, &followed.collect::<Vec<_>>()).await?;
        }
        Ok(Closed::ByClient)
    };
    tokio::select! {
        closed = listening => closed,
        closed = sending => closed,
    }
}

/// Gives `told` what is new in `project`, and why that ended as the last message.
async fn tell_news(
    scheduler: Scheduler,
    project: ProjectName,
    after: Option<u64>,
    told: mpsc::Sender<(ProjectName, Vec<Response>)>,
) {
    let mut telling = pin!(async {
        let mut subscription = scheduler.subscribe(project.clone(), after).await?;
        loop {
            let messages = subscription.next().await?;
            // It fails only if the connection ends, and this task with it.
            let _ = told.send((project.clone(), messages)).await;
        }
    });
    // Otherwise the client would not hear that the project is not followed anymore.
    let ended: Result<Infallible, Error> = poll_fn(|cx| {
        let polled = catch_unwind(AssertUnwindSafe(|| telling.as_mut().poll(cx)));
        polled.unwrap_or_else(|_| Poll::Ready(Err(Error::other("nook panicked"))))
    })
    .await;
    let Err(error) = ended;
    let failed = Response::error(ErrorCode::RequestFailed, describe(&error));
    let _ = told.send((project.clone(), vec![failed])).await;
}

/// Something that a client follows as a whole, not by its events.
enum Changing {
    Usage(Watcher),
    Projects(Box<ProjectsWatcher>),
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
mod tests;
