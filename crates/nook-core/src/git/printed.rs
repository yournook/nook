//! Reading what git prints while it runs, so that nobody has to keep all of it.

use std::io::{self, Read, Take, Write};
use std::process::{Child, ChildStdout, Stdio};
use std::thread::{self, JoinHandle};

use super::Git;
use crate::Error;
use crate::spawn;

/// How many bytes are kept of what git says about errors. They are the last ones, because the
/// reason of a failure comes after all warnings.
const SAID: usize = 4096;

impl Git {
    /// What git prints, but at most `limit` bytes of it. `cut` follows if git has more.
    pub(crate) fn stream(mut self, limit: u64, cut: &'static str) -> Result<Printed, Error> {
        self.command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child =
            spawn::spawn_blocking(&mut self.command).map_err(|error| self.failed(error))?;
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
mod tests {
    use std::io::Read as _;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use nook_test_support::{TempHome, TestRepo};
    use rustix::process::{Pid, test_kill_process};

    use super::SAID;
    use crate::git::git;

    #[test]
    fn a_git_whose_output_nobody_wants_anymore_is_stopped() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        // More than fits into a pipe, so that git cannot end by itself.
        repo.write("a.txt", "x".repeat(1_000_000)).commit("huge");
        let printed = git(repo.path(), ["cat-file", "blob", "HEAD:a.txt"]);
        let mut printed = printed.stream(u64::MAX, "").unwrap();
        printed.read_exact(&mut [0; 10]).unwrap();
        let id = Pid::from_child(&printed.child);
        assert!(test_kill_process(id).is_ok());

        drop(printed);

        // One that has ended, but that nobody has waited for, would still be there.
        assert!(test_kill_process(id).is_err());
    }

    #[test]
    fn only_an_output_over_the_limit_is_cut() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("a.txt", "abcdef").commit("small");
        let read = |limit| {
            let printed = git(repo.path(), ["cat-file", "blob", "HEAD:a.txt"]);
            let mut text = String::new();
            let mut printed = printed.stream(limit, " and more").unwrap();
            assert_eq!(printed.read(&mut []).unwrap(), 0, "it is not the end");
            printed.read_to_string(&mut text).unwrap();
            text
        };

        assert_eq!(read(7), "abcdef");
        assert_eq!(read(6), "abcdef");
        assert_eq!(read(5), "abcde and more");
    }

    #[test]
    fn a_git_with_more_errors_than_fit_into_a_pipe_ends_and_the_last_ones_are_kept() {
        // What git prints, or why it failed, first in pieces and then at once.
        let run = |code: u8| {
            let home = TempHome::new();
            let repo = TestRepo::init(home.path().join("repo"));
            let loud = format!(
                "alias.loud=!head -c 1000000 /dev/zero | tr '\\0' e >&2; echo printed; \
                 echo last >&2; exit {code}"
            );
            let git = || git(repo.path(), ["-c", &*loud, "loud"]);
            let mut text = String::new();
            let read = git().stream(100, "").unwrap().read_to_string(&mut text);
            let read = read.map(|_| text).map_err(|error| error.to_string());
            let bytes = git().bytes_up_to(100).map_err(|error| error.to_string());
            [read, bytes.map(|bytes| String::from_utf8(bytes).unwrap())]
        };
        let (sender, ended) = mpsc::channel();
        // On a thread, because a git that waits for its reader never ends.
        thread::spawn(move || {
            for code in [0, 3] {
                sender.send(run(code)).unwrap();
            }
        });

        // Long enough for every machine. A test that passes does not wait for it.
        let next = || ended.recv_timeout(Duration::from_secs(60)).unwrap();
        let (succeeded, failed) = (next(), next());

        for printed in succeeded {
            assert_eq!(printed.as_deref(), Ok("printed\n"));
        }
        for error in failed {
            let error = error.unwrap_err();
            let (_, said) = error.split_once(" failed: ").unwrap();
            assert!(!said.contains(" failed: "), "it is said once: {error}");
            assert_eq!(said.len(), SAID - 1, "without the line break: {said}");
            assert!(said.ends_with("eelast"), "{said}");
        }
    }
}
