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

const TRIES: usize = 100;

/// How late somebody can open it who found it before it was answered.
const LATE: Duration = Duration::from_secs(5);

/// It is empty when this is dropped, so nothing that a test started waits longer than the test,
/// also if the test fails.
#[derive(Debug)]
pub struct SilentFile(PathBuf);

impl SilentFile {
    /// Nothing may be at `path` yet.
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

    /// Git reads `file` in the clone of `repo` through this one, once there is something at
    /// [`slow`](Self::slow). It has begun to wait when there is something at
    /// [`asked`](Self::asked).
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
        // On a Mac, only one of several readers goes on when somebody opens the other end for a
        // moment, and a slow one can miss it. Without a reader, this end cannot be opened like
        // this.
        let mut writes = File::options();
        writes
            .write(true)
            .custom_flags(OFlags::NONBLOCK.bits().cast_signed());
        let mut moment = Duration::from_millis(1);
        for _ in 0..TRIES {
            let Ok(opened) = writes.open(&pipe) else {
                // On a busy machine, somebody can have found this one before the rename, and open
                // it only now. They go on as soon as nobody has the other end open any more.
                let late = File::options().read(true).write(true).open(&pipe)?;
                thread::spawn(move || {
                    sleep(LATE);
                    drop(late);
                });
                return fs::remove_file(&pipe);
            };
            sleep(moment);
            drop(opened);
            sleep(moment);
            moment = moment.saturating_mul(2).min(Duration::from_millis(100));
        }
        Err(io::Error::other("somebody still reads it"))
    }
}

impl Drop for SilentFile {
    fn drop(&mut self) {
        if let Err(error) = self.answer() {
            eprintln!("could not let {} answer: {error}", self.0.display());
        }
    }
}
