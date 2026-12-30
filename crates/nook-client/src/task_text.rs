//! Reading a long text of a task, which comes from the daemon in pieces.

use std::fmt;
use std::io::{self, BufRead as _, BufReader, Read};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;

use anyhow::Context;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::{Request, Response};
use nook_protocol::task::TaskId;
use nook_protocol::task_text::{TaskText, TextPiece};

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
        goes_on: Box<dyn FnMut() -> bool + 'a>,
    ) -> anyhow::Result<TextReader<'a>> {
        let request = Request::ReadText {
            project,
            task: id,
            text,
        };
        self.read_pieces(&request, goes_on)
    }

    /// Reads the text with which the daemon answers `request`, as long as `goes_on` says yes.
    pub(crate) fn read_pieces<'a>(
        &'a mut self,
        request: &Request,
        mut goes_on: Box<dyn FnMut() -> bool + 'a>,
    ) -> anyhow::Result<TextReader<'a>> {
        match self.request_while(request, &mut goes_on)? {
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
mod tests;
