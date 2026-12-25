//! Reading what git prints while it runs, so that nobody has to keep all of it.

use std::io::{self, Read, Take};
use std::process::{Child, ChildStdout, Stdio};

use super::Git;
use crate::Error;
use crate::spawn;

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
        Ok(Printed {
            git: self,
            child,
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
    stdout: Take<ChildStdout>,
    cut: &'static str,
    /// What is left of the text that follows the output, once that is over.
    end: Option<&'static [u8]>,
}

impl Printed {
    /// Finds out why the output is over, and returns what follows it.
    fn finish(&mut self) -> io::Result<&'static [u8]> {
        // One more byte tells whether git had more than fits. At the end, there is none.
        self.stdout.set_limit(1);
        if self.stdout.read(&mut [0])? == 1 {
            return Ok(self.cut.as_bytes());
        }
        let mut said = Vec::new();
        if let Some(stderr) = &mut self.child.stderr {
            stderr.read_to_end(&mut said)?;
        }
        if self.child.wait()?.success() {
            Ok(b"")
        } else {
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

    use nook_test_support::{TempHome, TestRepo};
    use rustix::process::{Pid, test_kill_process};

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
}
