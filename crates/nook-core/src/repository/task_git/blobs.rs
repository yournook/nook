//! Reading many blobs with one Git.

use std::fs::File;
use std::io::{self, BufRead as _, BufReader, PipeWriter, Read as _, Write as _};
use std::os::fd::OwnedFd;

use crate::Error;
use crate::repository::git::Printed;
use crate::repository::task_git::TaskGit;
use crate::system::spawn;

/// Reads blobs with one Git, which starts with the first one.
#[derive(Debug)]
pub(crate) struct Blobs<'a> {
    git: &'a TaskGit,
    running: Option<Running>,
}

/// A Git that answers one question after the other. The next one is written only when the answer to
/// the last one is read, so neither side waits for the other with a full pipe.
#[derive(Debug)]
struct Running {
    questions: PipeWriter,
    answers: BufReader<Printed>,
}

impl<'a> Blobs<'a> {
    pub(super) fn new(git: &'a TaskGit) -> Self {
        Self { git, running: None }
    }

    /// The content of the blob `id`, or `None` if it has more than `limit` bytes.
    ///
    /// # Errors
    ///
    /// Fails if there is no such blob or it cannot be read. The next one can be read all the same.
    pub(crate) fn read(&mut self, id: &str, limit: usize) -> Result<Option<Vec<u8>>, Error> {
        let mut running = match self.running.take() {
            Some(running) => running,
            None => self.start()?,
        };
        let content = running.content(id, limit).map_err(|error| {
            // It is an `Error` already if git has failed.
            let failed = error.downcast();
            failed.unwrap_or_else(|error| Error::git("cat-file", error))
        })?;
        // After an error, the next blob gets a new Git: this one may have ended.
        self.running = Some(running);
        Ok(content)
    }

    fn start(&self) -> Result<Running, Error> {
        let git = self.git.git(["cat-file", "--batch-command"]);
        let (read, questions) = spawn::pipe().map_err(|error| git.failed(error))?;
        let git = git.input(File::from(OwnedFd::from(read)));
        Ok(Running {
            questions,
            answers: BufReader::new(git.stream(u64::MAX, "")?),
        })
    }
}

impl Running {
    fn content(&mut self, id: &str, limit: usize) -> io::Result<Option<Vec<u8>>> {
        let size = self.size("info", id)?;
        if size > limit {
            return Ok(None);
        }
        if self.size("contents", id)? != size {
            return Err(io::Error::other(format!("{id} has changed")));
        }
        // A line break follows it.
        let mut content = vec![0; size + 1];
        self.answers.read_exact(&mut content)?;
        content.pop();
        Ok(Some(content))
    }

    /// Asks for `what` of the blob `id`. The answer begins with its size.
    fn size(&mut self, what: &str, id: &str) -> io::Result<usize> {
        self.questions
            .write_all(format!("{what} {id}\n").as_bytes())?;
        let mut answer = String::new();
        self.answers.read_line(&mut answer)?;
        let size = answer.trim_end().strip_prefix(id);
        let size = size.and_then(|answer| answer.strip_prefix(" blob ")?.parse().ok());
        size.ok_or_else(|| io::Error::other(answer.trim_end()))
    }
}

#[cfg(test)]
mod tests;
