use std::fs::File;
use std::io::{self, BufRead as _, BufReader, PipeWriter, Read as _, Write as _};
use std::os::fd::OwnedFd;

use crate::Error;
use crate::repository::git::Printed;
use crate::repository::task_git::TaskGit;
use crate::system::spawn;

#[derive(Debug)]
pub(crate) struct Blobs<'a> {
    git: &'a TaskGit,
    running: Option<Running>,
}

/// The next question is written only when the last answer is read, so neither side waits for the
/// other with a full pipe.
#[derive(Debug)]
struct Running {
    questions: PipeWriter,
    answers: BufReader<Printed>,
}

impl<'a> Blobs<'a> {
    pub(super) fn new(git: &'a TaskGit) -> Self {
        Self { git, running: None }
    }

    /// `None` if the blob has more than `limit` bytes.
    pub(crate) fn read(&mut self, id: &str, limit: usize) -> Result<Option<Vec<u8>>, Error> {
        let mut running = match self.running.take() {
            Some(running) => running,
            None => self.start()?,
        };
        let content = running.content(id, limit).map_err(|error| {
            let failed = error.downcast();
            failed.unwrap_or_else(|error| Error::git("cat-file", error))
        })?;
        // After an error, this Git may have ended.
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
        let mut content = vec![0; size + 1];
        self.answers.read_exact(&mut content)?;
        content.pop();
        Ok(Some(content))
    }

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
