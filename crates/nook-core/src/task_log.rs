//! The log files that hold the output of a task's processes.
//!
//! Each process writes its standard output and standard error straight to two
//! files in the task's log directory, so nothing decodes or reorders the bytes,
//! and what was written is kept when the daemon crashes.
//!
//! While a process runs, the daemon checks the size of its files every
//! [`TRIM_INTERVAL`] and cuts off what is over [`LIMIT`], so a file can be larger
//! for that long. The process is not stopped and does not notice, so the limit
//! never changes a verdict.
//!
//! A pipe would give an exact limit, but it changes how processes behave. One
//! that outlives the step would be killed by its next write, and on macOS Node.js
//! loses what is still in its buffer when a script calls `process.exit()`.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::sleep;

use crate::Error;

/// The largest size of one log file, in bytes.
pub(crate) const LIMIT: u64 = 64 * 1024 * 1024;

/// The end of a log file whose output was over the limit.
pub(crate) const CUT: &str = "\n[nook: output over the limit of 64 MiB was cut off here]\n";

/// How much of the beginning of a log file never changes once it is written.
/// While the step runs, what comes after it can still be cut off and replaced by
/// the line that says so.
pub const SETTLED: u64 = LIMIT - CUT.len() as u64;

/// How often the log files of a running process are trimmed.
const TRIM_INTERVAL: Duration = Duration::from_millis(100);

/// The name of the logs of the `number`th check, from 1.
pub(crate) fn check_step(number: usize) -> String {
    format!("check-{number}")
}

/// A step of a task, which has logs of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Setup,
    Agent,
    /// The check at this position, from 1.
    Check(usize),
}

impl Step {
    /// The name of the logs of the step.
    pub(crate) fn id(self) -> String {
        match self {
            Self::Setup => "setup".to_owned(),
            Self::Agent => "agent".to_owned(),
            Self::Check(number) => check_step(number),
        }
    }
}

/// The log files of one step.
#[derive(Debug)]
pub(crate) struct LogFiles {
    pub(crate) step: Step,
    pub(crate) stdout: PathBuf,
    pub(crate) stderr: PathBuf,
}

fn stream(logs: &Path, name: &str, stream: &str) -> PathBuf {
    logs.join(format!("{name}.{stream}"))
}

/// The logs that exist in `logs`, in the order the steps of a task run.
pub(crate) fn existing(logs: &Path) -> Vec<LogFiles> {
    let log_of = |step: Step| LogFiles {
        step,
        stdout: stream(logs, &step.id(), "stdout"),
        stderr: stream(logs, &step.id(), "stderr"),
    };
    let before_checks = [Step::Setup, Step::Agent]
        .map(log_of)
        .into_iter()
        .filter(|log| log.stdout.exists());
    let checks = (1..)
        .map(|number| log_of(Step::Check(number)))
        .take_while(|log| log.stdout.exists());
    before_checks.chain(checks).collect()
}

/// Deletes the log directory `logs` of a task and returns whether there was one.
///
/// # Errors
///
/// Returns [`Error::DeleteTaskLogs`] if the directory cannot be deleted.
pub(crate) fn delete(logs: &Path) -> Result<bool, Error> {
    match fs::remove_dir_all(logs) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(Error::DeleteTaskLogs {
            path: logs.to_path_buf(),
            source,
        }),
    }
}

/// Cuts off what is over [`LIMIT`] in `file`, which is open for appending, and
/// ends it with [`CUT`]. What a process writes meanwhile or later makes the file
/// too large again, and the next call removes it.
fn trim(mut file: &File) -> io::Result<()> {
    if file.metadata()?.len() > LIMIT {
        file.set_len(SETTLED)?;
        file.write_all(CUT.as_bytes())?;
    }
    Ok(())
}

/// Trims the logs in `logs` that a daemon which crashed left untrimmed.
pub(crate) fn trim_existing(logs: &Path) {
    for path in existing(logs)
        .into_iter()
        .flat_map(|log| [log.stdout, log.stderr])
    {
        let trimmed = OpenOptions::new()
            .append(true)
            .open(&path)
            .and_then(|file| trim(&file));
        if let Err(error) = trimmed {
            tracing::error!(path = %path.display(), %error, "could not trim a task log");
        }
    }
}

/// Keeps the log files of a running process within [`LIMIT`].
#[derive(Debug)]
pub(crate) struct Trimmer {
    /// Dropped to tell `trimming` that the process has ended.
    running: oneshot::Sender<()>,
    trimming: JoinHandle<()>,
}

impl Trimmer {
    fn start(files: [File; 2]) -> Self {
        let (running, mut ended) = oneshot::channel();
        let trimming = tokio::spawn(async move {
            loop {
                let last = tokio::select! {
                    _ = &mut ended => true,
                    () = sleep(TRIM_INTERVAL) => false,
                };
                for file in &files {
                    if let Err(error) = trim(file)
                        && last
                    {
                        tracing::error!(%error, "could not trim a task log");
                    }
                }
                if last {
                    return;
                }
            }
        });
        Self { running, trimming }
    }

    /// Trims the files for the last time. Call it once the process group is gone.
    pub(crate) async fn finish(self) {
        drop(self.running);
        // A panic is already reported by the panic hook.
        let _ = self.trimming.await;
    }
}

/// Sends the standard output and error of `command` to `<name>.stdout` and
/// `<name>.stderr` in `logs`, replacing what an earlier run wrote. The directory
/// is created if needed. It and the files are accessible only by their owner.
/// The returned [`Trimmer`] limits their size. Must be called inside a Tokio
/// runtime.
///
/// # Errors
///
/// Returns [`Error::OpenTaskLog`] if the directory or a file cannot be created.
pub(crate) fn redirect(command: &mut Command, logs: &Path, name: &str) -> Result<Trimmer, Error> {
    let ([stdout, stderr], trimmer) = create(logs, name)?;
    command.stdout(stdout).stderr(stderr);
    Ok(trimmer)
}

/// Creates the log files of [`redirect`], for the standard output and error, and
/// leaves it to the caller to write to them.
///
/// # Errors
///
/// Returns the errors of [`redirect`].
pub(crate) fn create(logs: &Path, name: &str) -> Result<([File; 2], Trimmer), Error> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(logs)
        .map_err(|source| Error::OpenTaskLog {
            path: logs.to_path_buf(),
            source,
        })?;
    let open = |kind: &str| {
        let path = stream(logs, name, kind);
        open(&path).map_err(|source| Error::OpenTaskLog { path, source })
    };
    let clone = |file: &File| {
        file.try_clone().map_err(|source| Error::OpenTaskLog {
            path: logs.to_path_buf(),
            source,
        })
    };
    let (stdout, stderr) = (open("stdout")?, open("stderr")?);
    let to_write = [clone(&stdout)?, clone(&stderr)?];
    Ok((to_write, Trimmer::start([stdout, stderr])))
}

/// The directory in `logs` for the files that the check `step` writes. It is
/// deleted with the logs.
pub(crate) fn check_dir(logs: &Path, step: &str) -> PathBuf {
    logs.join(format!("{step}.files"))
}

/// Creates the empty directory `path`, replacing that of an earlier run. It is
/// accessible only by its owner.
///
/// # Errors
///
/// Returns [`Error::CheckDirectory`] if the directory cannot be created, or the
/// earlier one cannot be deleted.
pub(crate) fn create_check_dir(path: &Path) -> Result<(), Error> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => DirBuilder::new().mode(0o700).create(path),
    }
    .map_err(|source| Error::CheckDirectory {
        path: path.to_path_buf(),
        source,
    })
}

/// Opens an empty file for appending. On Linux, a process that opens
/// `/dev/stdout` gets its own offset in the file. Without append mode, it and
/// the other processes would overwrite each other's output.
fn open(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    file.set_len(0)?;
    Ok(file)
}
