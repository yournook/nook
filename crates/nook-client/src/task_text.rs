//! Reading a long text of a task, which comes from the daemon in pieces.

use std::fmt;
use std::io::{self, BufRead as _, BufReader, Read};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;

use anyhow::Context;
use nook_core::project::ProjectName;
use nook_core::protocol::{Request, Response};
use nook_core::task::TaskId;
use nook_core::task_text::{TaskText, TextPiece};

use crate::patience::{NotWanted, Patience};
use crate::{Connection, Refusal, has_hung_up, unexpected};

impl Connection {
    /// Reads `text` of the task `id` of `project`. The connection can be used again after the
    /// end of the text. It is closed if the reader is dropped before that.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Connection::request`] and the error that the daemon answers
    /// with, for example that there is no such text.
    pub fn read_text(
        &mut self,
        project: ProjectName,
        id: TaskId,
        text: TaskText,
    ) -> anyhow::Result<TextReader<'_>> {
        self.read_text_while(project, id, text, Box::new(|| true))
    }

    fn read_text_while<'a>(
        &'a mut self,
        project: ProjectName,
        id: TaskId,
        text: TaskText,
        mut goes_on: Box<dyn FnMut() -> bool + 'a>,
    ) -> anyhow::Result<TextReader<'a>> {
        let request = Request::ReadText {
            project,
            task: id,
            text,
        };
        match self.request_while(&request, &mut goes_on)? {
            Response::TaskText(piece) => Ok(TextReader {
                daemon: &mut self.reader,
                restarts: piece.restarts,
                piece,
                taken: 0,
                read: 0,
                goes_on: GoesOn(goes_on),
            }),
            other => Err(unexpected(other)),
        }
    }

    /// The whole rest of a text, and whether it begins again, see [`TextReader::restarts`].
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Connection::read_text`], and fails if the text breaks off, or
    /// if `goes_on` says no before all of it is here. The connection is of no use then.
    pub fn whole_text(
        &mut self,
        project: ProjectName,
        id: TaskId,
        text: TaskText,
        goes_on: impl FnMut() -> bool,
    ) -> anyhow::Result<(bool, Vec<u8>)> {
        let mut reader = self.read_text_while(project, id, text, Box::new(goes_on))?;
        let mut bytes = Vec::new();
        let read = reader.read_to_end(&mut bytes);
        read.context("could not read all of it from the daemon")?;
        Ok((reader.restarts, bytes))
    }
}

/// A text that comes from the daemon. Only one piece of it is in memory. A read fails if the
/// daemon could not read on, or is gone before the end.
#[derive(Debug)]
pub struct TextReader<'a> {
    daemon: &'a mut BufReader<UnixStream>,
    /// Whether the text begins again, because it is shorter now than what was read of it
    /// before.
    pub restarts: bool,
    piece: TextPiece,
    /// How much of `piece` was read.
    taken: usize,
    /// How many bytes of the text were read so far.
    pub read: u64,
    goes_on: GoesOn<'a>,
}

/// Says whether the text is still wanted.
struct GoesOn<'a>(Box<dyn FnMut() -> bool + 'a>);

impl fmt::Debug for GoesOn<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GoesOn")
    }
}

impl Read for TextReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.taken == self.piece.bytes.len() && !self.piece.is_last {
            // Pieces that come one right after the other leave no time to look in between.
            if !(self.goes_on.0)() {
                return Err(io::Error::other(NotWanted));
            }
            let next = Patience::BETWEEN_PIECES.receive(self.daemon, &mut self.goes_on.0);
            self.piece = match next {
                Ok(Response::TaskText(piece)) => piece,
                Ok(other) => return Err(io::Error::other(Refusal::from(other))),
                Err(error) if has_hung_up(&error) => {
                    return Err(io::Error::other("the daemon stopped"));
                }
                Err(error) => return Err(error),
            };
            self.taken = 0;
        }
        let read = (&self.piece.bytes[self.taken..]).read(buffer)?;
        self.taken += read;
        self.read += read as u64;
        Ok(read)
    }
}

impl Drop for TextReader<'_> {
    fn drop(&mut self) {
        if !self.piece.is_last {
            // The rest would be taken for the answer to the next request. A part of it can be
            // here already.
            let here = self.daemon.buffer().len();
            self.daemon.consume(here);
            // It fails only if the connection has ended.
            let _ = self.daemon.get_ref().shutdown(Shutdown::Both);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufReader, Read as _, Write as _};
    use std::os::unix::net::UnixStream;

    use nook_core::protocol::{ErrorCode, Request, Response};
    use nook_core::task::TaskId;
    use nook_core::task_text::{TaskText, TextPiece};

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
}
