//! A file that does not answer, as on a network disk that is gone.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::{self, sleep};
use std::time::Duration;

use rustix::fs::OFlags;

use crate::TestRepo;
use crate::process::output;

/// How often the readers are let go on. With the pauses, that takes about 20 seconds.
const TRIES: usize = 100;

/// How late somebody can open it who found it before it was answered.
const LATE: Duration = Duration::from_secs(5);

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

    /// Gives the clone of `repo` a filter with which Git reads its file `file` through this one, once
    /// there is something at [`slow`](Self::slow). Until then, the filter changes nothing. Git has
    /// begun to wait when there is something at [`asked`](Self::asked).
    pub fn hold_up(&self, repo: &TestRepo) {
        let filter = format!(
            "if [ -e '{}' ]; then touch '{}'; cat '{}'; else cat; fi",
            self.slow().display(),
            self.asked().display(),
            self.0.display(),
        );
        repo.git(&["config", "filter.wait.clean", &filter]);
        repo.write(".git/info/attributes", "file filter=wait\n");
    }

    #[must_use]
    pub fn slow(&self) -> PathBuf {
        self.0.with_extension("slow")
    }

    #[must_use]
    pub fn asked(&self) -> PathBuf {
        self.0.with_extension("asked")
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
        if !let_go(&pipe) {
            return Err(io::Error::other("somebody still reads it"));
        }
        // On a busy machine, somebody can have found this one before the rename, and open it only
        // now. They go on as soon as nobody has the other end open any more, which is also so if
        // the test ends before that.
        let late = File::options().read(true).write(true).open(&pipe)?;
        thread::spawn(move || {
            sleep(LATE);
            drop(late);
        });
        fs::remove_file(&pipe)
    }
}

/// Lets those go on that wait for `pipe`, and tells whether nobody is left.
///
/// Somebody who opens the other end for a moment lets the readers go on. But on a Mac, only one of
/// several does, and one that is slow can miss it. Without a reader, this end cannot be opened like
/// this.
fn let_go(pipe: &Path) -> bool {
    let mut writes = File::options();
    writes
        .write(true)
        .custom_flags(OFlags::NONBLOCK.bits().cast_signed());
    let mut moment = Duration::from_millis(1);
    for _ in 0..TRIES {
        let Ok(opened) = writes.open(pipe) else {
            return true;
        };
        sleep(moment);
        drop(opened);
        sleep(moment);
        moment = moment.saturating_mul(2).min(Duration::from_millis(100));
    }
    false
}

impl Drop for SilentFile {
    fn drop(&mut self) {
        if let Err(error) = self.answer() {
            eprintln!("could not let {} answer: {error}", self.0.display());
        }
    }
}
