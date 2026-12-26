//! A file that does not answer, as on a network disk that is gone.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use rustix::fs::OFlags;

use crate::process::output;

/// How long the readers may take to end.
const LIMIT: Duration = Duration::from_secs(20);

/// A file that keeps whoever reads it waiting, until this is dropped. It is empty then, so nothing
/// that a test started waits longer than the test, also if the test fails.
#[derive(Debug)]
pub struct SilentFile(PathBuf);

impl SilentFile {
    /// Makes the file at `path`, where nothing may be yet.
    ///
    /// # Panics
    ///
    /// Panics if that fails.
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        let made = output(Command::new("mkfifo").arg(&path).stdin(Stdio::null()));
        assert!(made.is_ok_and(|made| made.status.success()));
        Self(path)
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Puts an empty file in its place, and lets those go on that wait for this one.
    fn answer(&self) -> io::Result<()> {
        let (pipe, empty) = (
            self.0.with_extension("pipe"),
            self.0.with_extension("empty"),
        );
        fs::hard_link(&self.0, &pipe)?;
        fs::write(&empty, "")?;
        fs::rename(&empty, &self.0)?;
        // Somebody who opens the other end for a moment lets the readers go on. But on a Mac, only
        // one of several does, and one that is slow can miss it. Without a reader, this end cannot
        // be opened like this.
        let mut writes = File::options();
        writes
            .write(true)
            .custom_flags(OFlags::NONBLOCK.bits().cast_signed());
        let (end, mut moment) = (Instant::now() + LIMIT, Duration::from_millis(1));
        while let Ok(opened) = writes.open(&pipe) {
            if Instant::now() > end {
                return Err(io::Error::other("somebody still reads it"));
            }
            sleep(moment);
            drop(opened);
            sleep(moment);
            moment = (moment * 2).min(Duration::from_millis(100));
        }
        fs::remove_file(&pipe)
    }
}

impl Drop for SilentFile {
    fn drop(&mut self) {
        if let Err(error) = self.answer() {
            eprintln!("could not let {} answer: {error}", self.0.display());
        }
    }
}
