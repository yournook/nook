//! One client connection: read a line, answer it, repeat.
//!
//! Lines are read with a size limit. A line over the limit is never buffered
//! whole: the reader keeps the first bytes, throws the rest away up to the
//! next newline, and reports the overflow, so a client cannot make the daemon
//! allocate without bound.

use std::io;

use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, split,
};

use crate::engine::Engine;
use crate::protocol::{MAX_LINE_BYTES, Response, Session};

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
}

/// Serves one connection until the client closes it: each line gets one
/// response line. Errors in a request are answered and never end the
/// connection, except a version mismatch that stops the daemon: the response
/// is written first, then the connection ends.
///
/// # Errors
///
/// Returns the I/O error of reading from or writing to `stream`.
pub(crate) async fn serve<S: AsyncRead + AsyncWrite>(
    stream: S,
    engine: &Engine,
) -> io::Result<Closed> {
    let (reader, mut writer) = split(stream);
    let mut reader = BufReader::new(reader);
    let mut session = Session::new();
    let mut buf = Vec::new();
    loop {
        let response = match read_line(&mut reader, &mut buf).await? {
            Line::Eof => return Ok(Closed::ByClient),
            Line::TooLong => Response::line_too_long(),
            Line::Complete => session.handle_line(engine, &buf).await,
        };
        let mut out = serde_json::to_vec(&response).map_err(io::Error::other)?;
        out.push(b'\n');
        writer.write_all(&out).await?;
        if response.stops_the_daemon() {
            return Ok(Closed::ToStopDaemon);
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader, duplex};

    use super::{Closed, Line, read_line, serve};
    use crate::engine::Engine;
    use crate::protocol::{ErrorCode, MAX_LINE_BYTES, PROTOCOL_VERSION, Response};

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
        let serving = serve(server, &engine);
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
}
