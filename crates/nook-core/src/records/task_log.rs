//! Each process writes straight to two files, so nothing reorders the bytes, and what was written
//! is kept when the daemon crashes. Every [`TRIM_INTERVAL`] the daemon cuts off what is over
//! [`LIMIT`]. The process does not notice, so the limit never changes a verdict.
//!
//! A later run has a directory of its own below that of the first one, see [`run_dir`], and so have
//! checks that a daemon runs again, see [`pass_dir`].
//!
//! A pipe would give an exact limit, but a process that outlives the step would be killed by its
//! next write, and on macOS Node.js loses what is still in its buffer when a script calls
//! `process.exit()`.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::sleep;

use crate::Error;
use crate::system::private;

pub use nook_protocol::task_log::*;

pub mod operations;

pub(crate) const LIMIT: u64 = 64 * 1024 * 1024;

pub(crate) const CUT: &str = "\n[nook: output over the limit of 64 MiB was cut off here]\n";

/// The limit of a log in which another command of the same step goes on, see [`go_on`].
const EARLIER_LIMIT: u64 = LIMIT / 4 * 3;

const EARLIER_CUT: &str =
    "\n[nook: output over 48 MiB was cut off here, to leave room for what follows]\n";

/// This much of the beginning of a log file never changes once it is written. While the step runs,
/// what comes after it can still be cut off.
pub const SETTLED: u64 = EARLIER_LIMIT - EARLIER_CUT.len() as u64;

const TRIM_INTERVAL: Duration = Duration::from_millis(100);

/// The name counts from 1 within the run.
#[must_use]
pub fn check_step(number: usize) -> String {
    format!("check-{number}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Setup,
    Agent,
    Check(usize),
    Teardown,
}

impl Step {
    #[must_use]
    pub fn id(self) -> String {
        match self {
            Self::Setup => "setup".to_owned(),
            Self::Agent => "agent".to_owned(),
            Self::Check(number) => check_step(number),
            Self::Teardown => "teardown".to_owned(),
        }
    }
}

#[derive(Debug)]
pub struct LogFiles {
    pub step: Step,
    pub stdout: PathBuf,
    pub stderr: PathBuf,
}

#[must_use]
pub fn stream(logs: &Path, name: &str, stream: &str) -> PathBuf {
    logs.join(format!("{name}.{stream}"))
}

#[must_use]
pub fn log_of(logs: &Path, step: Step) -> LogFiles {
    LogFiles {
        step,
        stdout: stream(logs, &step.id(), "stdout"),
        stderr: stream(logs, &step.id(), "stderr"),
    }
}

/// The logs in `logs`, the directory of one run, in the order the steps run.
#[must_use]
pub fn existing(logs: &Path) -> Vec<LogFiles> {
    let log_of = |step| log_of(logs, step);
    let is_there = |log: &LogFiles| log.stdout.try_exists().unwrap_or(false);
    let before_checks = [Step::Setup, Step::Agent]
        .map(log_of)
        .into_iter()
        .filter(is_there);
    let checks = (1..)
        .map(|number| log_of(Step::Check(number)))
        .take_while(is_there);
    let teardown = Some(log_of(Step::Teardown)).filter(is_there);
    before_checks.chain(checks).chain(teardown).collect()
}

/// The directory is `logs` itself for the first run, and `run-<run>` in it for a later one.
pub(crate) fn run_dir(logs: &Path, run: u32) -> PathBuf {
    if run <= 1 {
        logs.to_path_buf()
    } else {
        logs.join(format!("run-{run}"))
    }
}

/// The ID is `step` itself for the first run, and `run-<run>/<step>` for a later one.
pub(crate) fn step_id(run: u32, step: &str) -> String {
    if run <= 1 {
        step.to_owned()
    } else {
        format!("run-{run}/{step}")
    }
}

/// The directory is `run` itself for the first pass, and `pass-<pass>` in it for a later one, which
/// a daemon began because the one before had stopped during the checks.
pub(crate) fn pass_dir(run: &Path, pass: u32) -> PathBuf {
    if pass <= 1 {
        run.to_path_buf()
    } else {
        run.join(format!("pass-{pass}"))
    }
}

/// The path of the logs of the check in the directory of its run, like [`pass_dir`].
pub(crate) fn pass_step(pass: u32, step: &str) -> String {
    if pass <= 1 {
        step.to_owned()
    } else {
        format!("pass-{pass}/{step}")
    }
}

pub(crate) fn agent_stdout(logs: &Path) -> PathBuf {
    stream(logs, &Step::Agent.id(), "stdout")
}

pub(crate) fn agent_stderr(logs: &Path) -> PathBuf {
    stream(logs, &Step::Agent.id(), "stderr")
}

/// The logs may not exist. `id` is as [`step_id`] and [`pass_step`] make it, and `logs` is the log
/// directory of the task. `None` if no step has such an ID, so what is returned never leads out of
/// `logs`.
pub(crate) fn with_id(logs: &Path, id: &str) -> Option<LogFiles> {
    let (run, in_run) = match id.strip_prefix("run-") {
        Some(rest) => rest.split_once('/')?,
        None => ("1", id),
    };
    let (pass, name) = match in_run.strip_prefix("pass-") {
        Some(rest) => rest.split_once('/')?,
        None => ("1", in_run),
    };
    let (run, pass) = (run.parse().ok()?, pass.parse().ok()?);
    let step = match name {
        // Only the checks of a run have more than one pass.
        "setup" if pass == 1 => Step::Setup,
        "agent" if pass == 1 => Step::Agent,
        "teardown" if pass == 1 => Step::Teardown,
        _ => Step::Check(name.strip_prefix("check-")?.parse().ok()?),
    };
    // A number can be written in more than one way.
    (step_id(run, &pass_step(pass, &step.id())) == id)
        .then(|| log_of(&pass_dir(&run_dir(logs, run), pass), step))
}

pub(crate) fn delete(logs: &Path) -> Result<bool, Error> {
    match fs::remove_dir_all(logs) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(Error::failed(
            format!("could not delete the task logs {}", logs.display()),
            source,
        )),
    }
}

/// `file` is open for appending, and gets [`CUT`] as its end. The next call cuts off what a process
/// writes meanwhile or later.
fn trim(file: &File) -> io::Result<()> {
    cut_off(file, LIMIT, CUT)
}

fn cut_off(mut file: &File, limit: u64, line: &str) -> io::Result<()> {
    if file.metadata()?.len() > limit {
        file.set_len(limit - line.len() as u64)?;
        file.write_all(line.as_bytes())?;
    }
    Ok(())
}

/// Trims what a daemon that crashed left. `logs` is the directory of one run.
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

    /// Call it once the process group is gone.
    pub(crate) async fn finish(self) {
        drop(self.running);
        // A panic is already reported by the panic hook.
        let _ = self.trimming.await;
    }
}

/// Creates `<name>.stdout` and `<name>.stderr` in `logs`, the directory of one run, in place of
/// those of an earlier start of the step. They are accessible only by their owner. Must be called
/// inside a Tokio runtime.
pub(crate) fn create(logs: &Path, name: &str) -> Result<([File; 2], Trimmer), Error> {
    open_both(logs, name, |file| file.set_len(0))
}

/// Like [`create`], but keeps what the earlier start wrote, up to [`EARLIER_LIMIT`], and adds
/// `line` after it.
pub(crate) fn go_on(logs: &Path, name: &str, line: &str) -> Result<([File; 2], Trimmer), Error> {
    open_both(logs, name, |mut file| {
        cut_off(file, EARLIER_LIMIT, EARLIER_CUT)?;
        file.write_all(format!("\n[nook: {line}]\n").as_bytes())
    })
}

fn open_both(
    logs: &Path,
    name: &str,
    begin: impl Fn(&File) -> io::Result<()>,
) -> Result<([File; 2], Trimmer), Error> {
    private::create_dir(logs).map_err(|source| not_opened(logs, source))?;
    let open = |kind: &str| {
        let path = stream(logs, name, kind);
        let opened = open(&path).and_then(|file| begin(&file).map(|()| file));
        opened.map_err(|source| not_opened(&path, source))
    };
    let clone = |file: &File| file.try_clone().map_err(|source| not_opened(logs, source));
    let (stdout, stderr) = (open("stdout")?, open("stderr")?);
    let to_write = [clone(&stdout)?, clone(&stderr)?];
    Ok((to_write, Trimmer::start([stdout, stderr])))
}

fn not_opened(path: &Path, source: io::Error) -> Error {
    Error::failed(
        format!("could not open the task log {}", path.display()),
        source,
    )
}

/// The files that the check `step` writes are here. They are deleted with the logs.
pub(crate) fn check_dir(logs: &Path, step: &str) -> PathBuf {
    logs.join(format!("{step}.files"))
}

/// Replaces the directory of an earlier start of the check. Only its owner can access it.
pub(crate) fn create_check_dir(path: &Path) -> Result<(), Error> {
    create_empty_dir(path).map_err(|source| {
        Error::failed(
            format!(
                "could not create the empty directory {} for a check",
                path.display()
            ),
            source,
        )
    })
}

fn create_empty_dir(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => DirBuilder::new().mode(0o700).create(path),
    }
}

/// The files that the adapter of the agent adds are here. They are deleted with the logs.
pub(crate) fn agent_files(logs: &Path) -> PathBuf {
    logs.join(format!("{}.files", Step::Agent.id()))
}

/// Replaces the `files` of an earlier start, each a name and its contents. Only their owner can
/// access them.
pub(crate) fn write_agent_files(logs: &Path, files: &[(String, String)]) -> Result<(), Error> {
    let dir = agent_files(logs);
    let write = || {
        private::create_dir(logs)?;
        create_empty_dir(&dir)?;
        files
            .iter()
            .try_for_each(|(name, text)| private::replace(&dir.join(name), text.as_bytes()))
    };
    write().map_err(|source| {
        let message = format!(
            "could not write the files for the agent in {}",
            dir.display()
        );
        Error::failed(message, source)
    })
}

/// On Linux, a process that opens `/dev/stdout` gets its own offset in the file. Without append
/// mode, it and the others would overwrite each other's output.
fn open(path: &Path) -> io::Result<File> {
    private::file().append(true).open(path)
}

#[cfg(test)]
mod tests;
