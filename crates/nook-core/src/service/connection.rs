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

use crate::run::account::sign_in::{NotAdded, SigningIn};
use crate::run::terminal::Attachment;
use crate::run::trial::Watched;
use crate::run::usage::Watcher;
use crate::service::engine::Engine;
use crate::service::peer::Peer;
use crate::service::protocol::{ErrorCode, MAX_LINE_BYTES, Reply, Response, Session, SessionInput};
use crate::service::scheduler::ProjectsWatcher;
use crate::service::subscription::Subscription;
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
mod tests;
