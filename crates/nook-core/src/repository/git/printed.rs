//! Reading what git prints while it runs, so that nobody has to keep all of it.

use std::io::{self, Read, Take, Write};
use std::process::{Child, ChildStdout, Stdio};
use std::thread::{self, JoinHandle};

use super::Git;
use crate::Error;
use crate::system::supervisor::git_group;

/// How many bytes are kept of what git says about errors. They are the last ones, because the
/// reason of a failure comes after all warnings.
const SAID: usize = 4096;

impl Git {
    /// What git prints, but at most `limit` bytes of it. `cut` follows if git has more.
    pub(crate) fn stream(mut self, limit: u64, cut: &'static str) -> Result<Printed, Error> {
        self.command
            .stdin(self.input.take().map_or_else(Stdio::null, Stdio::from))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = git_group::start(&mut self.command).map_err(|error| self.failed(error))?;
        let stdout = child.stdout.take().expect("the output is a pipe");
        let mut stderr = child.stderr.take().expect("the errors are a pipe");
        // Git waits when a pipe is full. `GIT_TRACE`, or a warning about each line of a file,
        // fills that of the errors, so they are read while the output is.
        let said = thread::spawn(move || {
            let mut end = End(Vec::new());
            // What cannot be read is missing in the error.
            let _ = io::copy(&mut stderr, &mut end);
            end.0
        });
        Ok(Printed {
            git: self,
            child,
            said: Some(said),
            stdout: stdout.take(limit),
            cut,
            end: None,
        })
    }
}

/// What a git prints, while it runs. Git waits while nobody reads, and is stopped when this
/// is dropped. The last read fails if git does.
#[derive(Debug)]
pub(crate) struct Printed {
    git: Git,
    child: Child,
    /// The thread that reads what git says about errors, and returns the end of it.
    said: Option<JoinHandle<Vec<u8>>>,
    stdout: Take<ChildStdout>,
    cut: &'static str,
    /// What is left of the text that follows the output, once that is over.
    end: Option<&'static [u8]>,
}

/// The last [`SAID`] bytes of what is written to it.
struct End(Vec<u8>);

impl Write for End {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        self.0.drain(..self.0.len().saturating_sub(SAID));
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Printed {
    /// All that is left.
    pub(super) fn into_bytes(mut self) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::new();
        match self.read_to_end(&mut bytes) {
            Ok(_) => Ok(bytes),
            Err(error) => {
                // It is an `Error` already if git has failed.
                let failed = error.downcast();
                Err(failed.unwrap_or_else(|error| self.git.failed(error)))
            }
        }
    }

    /// Finds out why the output is over, and returns what follows it.
    fn finish(&mut self) -> io::Result<&'static [u8]> {
        // One more byte tells whether git had more than fits. At the end, there is none.
        self.stdout.set_limit(1);
        if self.stdout.read(&mut [0])? == 1 {
            return Ok(self.cut.as_bytes());
        }
        let said = self.said.take().and_then(|said| said.join().ok());
        if self.child.wait()?.success() {
            Ok(b"")
        } else {
            let said = said.unwrap_or_default();
            let said = String::from_utf8_lossy(&said);
            Err(io::Error::other(self.git.failed(said.trim())))
        }
    }
}

impl Read for Printed {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut end = match self.end {
            Some(end) => end,
            None => match self.stdout.read(buffer)? {
                0 if buffer.is_empty() => return Ok(0),
                0 => self.finish()?,
                read => return Ok(read),
            },
        };
        let read = end.read(buffer);
        self.end = Some(end);
        read
    }
}

impl Drop for Printed {
    fn drop(&mut self) {
        // Both fail only if it has ended already.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests;
