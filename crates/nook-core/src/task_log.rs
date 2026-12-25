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
//! The first run of a task keeps its logs in the log directory of the task. A
//! later run, such as a recheck, has a directory of its own below it, so that it
//! does not replace the logs of an earlier one. [`run_dir`] says where, and
//! [`step_id`] names a step so that the name is unique across runs. If a daemon runs the checks
//! of a run again because the one before had stopped, they have a directory below that of the
//! run, see [`pass_dir`].
//!
//! A pipe would give an exact limit, but it changes how processes behave. One
//! that outlives the step would be killed by its next write, and on macOS Node.js
//! loses what is still in its buffer when a script calls `process.exit()`.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::sleep;

use crate::Error;
use crate::private;

/// The largest size of one log file, in bytes.
pub(crate) const LIMIT: u64 = 64 * 1024 * 1024;

/// The end of a log file whose output was over the limit.
pub(crate) const CUT: &str = "\n[nook: output over the limit of 64 MiB was cut off here]\n";

/// How large a log file can be if another command of the same step goes on in it, see [`go_on`].
/// The rest is for the output of that one.
const EARLIER_LIMIT: u64 = LIMIT / 4 * 3;

/// The end of an earlier output that was over [`EARLIER_LIMIT`].
const EARLIER_CUT: &str =
    "\n[nook: output over 48 MiB was cut off here, to leave room for what follows]\n";

/// How much of the beginning of a log file never changes once it is written.
/// While the step runs, what comes after it can still be cut off and replaced by
/// the line that says so.
pub const SETTLED: u64 = EARLIER_LIMIT - EARLIER_CUT.len() as u64;

/// What a line has in it if it reports a failure.
const FAILURES: [&[u8]; 3] = [b"FAILED", b"panicked", b"MISSED"];

/// Whether `line` of a log looks like the report of a failure.
#[must_use]
pub fn reports_failure(line: &[u8]) -> bool {
    let has = |word: &[u8]| line.windows(word.len()).any(|part| part == word);
    let is_error = line
        .get(..5)
        .is_some_and(|start| start.eq_ignore_ascii_case(b"error"));
    is_error || FAILURES.into_iter().any(has)
}

/// How often the log files of a running process are trimmed.
const TRIM_INTERVAL: Duration = Duration::from_millis(100);

/// The name of the logs of the `number`th check, from 1, within its run.
pub(crate) fn check_step(number: usize) -> String {
    format!("check-{number}")
}

/// The directory of the logs of run `run`, from 1, of a task whose log directory
/// is `logs`: `logs` itself for the first run, and `run-<run>` in it for a later
/// one.
pub(crate) fn run_dir(logs: &Path, run: u32) -> PathBuf {
    if run <= 1 {
        logs.to_path_buf()
    } else {
        logs.join(format!("run-{run}"))
    }
}

/// The ID of `step`, such as `check-1`, in run `run` of a task: the step itself
/// for the first run, and `run-<run>/<step>` for a later one.
pub(crate) fn step_id(run: u32, step: &str) -> String {
    if run <= 1 {
        step.to_owned()
    } else {
        format!("run-{run}/{step}")
    }
}

/// The directory of the logs of the checks in pass `pass`, from 1, of a run whose directory is
/// `run`: `run` itself for the first pass, and `pass-<pass>` in it for a later one, which a
/// daemon began because the one before had stopped during the checks.
pub(crate) fn pass_dir(run: &Path, pass: u32) -> PathBuf {
    if pass <= 1 {
        run.to_path_buf()
    } else {
        run.join(format!("pass-{pass}"))
    }
}

/// The name of the check `step` within its run, which says where its logs are in the directory
/// of the run, like [`pass_dir`].
pub(crate) fn pass_step(pass: u32, step: &str) -> String {
    if pass <= 1 {
        step.to_owned()
    } else {
        format!("pass-{pass}/{step}")
    }
}

/// A step of a task, which has logs of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Setup,
    Agent,
    /// The check at this position, from 1.
    Check(usize),
    Teardown,
}

impl Step {
    /// The name of the logs of the step.
    pub(crate) fn id(self) -> String {
        match self {
            Self::Setup => "setup".to_owned(),
            Self::Agent => "agent".to_owned(),
            Self::Check(number) => check_step(number),
            Self::Teardown => "teardown".to_owned(),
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

/// The file with the standard output of the agent in `logs`, the directory of one run.
pub(crate) fn agent_stdout(logs: &Path) -> PathBuf {
    stream(logs, &Step::Agent.id(), "stdout")
}

/// The file with its standard error, which stays empty if it runs on a terminal.
pub(crate) fn agent_stderr(logs: &Path) -> PathBuf {
    stream(logs, &Step::Agent.id(), "stderr")
}

/// The logs of `step` in `logs`, the directory of one run.
fn log_of(logs: &Path, step: Step) -> LogFiles {
    LogFiles {
        step,
        stdout: stream(logs, &step.id(), "stdout"),
        stderr: stream(logs, &step.id(), "stderr"),
    }
}

/// The logs of the step with the ID `id`, as [`step_id`] and [`pass_step`] make it, whether they
/// exist or not. `logs` is the log directory of the task. `None` if no step has such an ID, so
/// what is returned never leads out of `logs`.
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
    // A number can be written in more than one way, but only one of them is the ID.
    (step_id(run, &pass_step(pass, &step.id())) == id)
        .then(|| log_of(&pass_dir(&run_dir(logs, run), pass), step))
}

/// The logs that exist in `logs`, the directory of one run, in the order the
/// steps run.
pub(crate) fn existing(logs: &Path) -> Vec<LogFiles> {
    let log_of = |step| log_of(logs, step);
    let before_checks = [Step::Setup, Step::Agent]
        .map(log_of)
        .into_iter()
        .filter(|log| log.stdout.exists());
    let checks = (1..)
        .map(|number| log_of(Step::Check(number)))
        .take_while(|log| log.stdout.exists());
    let teardown = Some(log_of(Step::Teardown)).filter(|log| log.stdout.exists());
    before_checks.chain(checks).chain(teardown).collect()
}

/// Deletes the log directory `logs` of a task and returns whether there was one.
///
/// # Errors
///
/// Fails if the directory cannot be deleted.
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

/// Cuts off what is over [`LIMIT`] in `file`, which is open for appending, and
/// ends it with [`CUT`]. What a process writes meanwhile or later makes the file
/// too large again, and the next call removes it.
fn trim(file: &File) -> io::Result<()> {
    cut_off(file, LIMIT, CUT)
}

/// Cuts off what is over `limit` in `file`, which is open for appending, and ends it with `line`.
fn cut_off(mut file: &File, limit: u64, line: &str) -> io::Result<()> {
    if file.metadata()?.len() > limit {
        file.set_len(limit - line.len() as u64)?;
        file.write_all(line.as_bytes())?;
    }
    Ok(())
}

/// Trims the logs in `logs`, the directory of one run, that a daemon which
/// crashed left untrimmed.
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

/// Creates `<name>.stdout` and `<name>.stderr` in `logs`, the directory of one
/// run, for the standard output and error of a step, replacing what an earlier
/// start of the step wrote, and returns them for the step to write to. The
/// directory is created if needed. It and the files are accessible only by their
/// owner. The returned [`Trimmer`] limits their size. Must be called inside a
/// Tokio runtime.
///
/// # Errors
///
/// Fails if the directory or a file cannot be created.
pub(crate) fn create(logs: &Path, name: &str) -> Result<([File; 2], Trimmer), Error> {
    open_both(logs, name, |file| file.set_len(0))
}

/// Like [`create`], but keeps what the earlier start wrote and adds `line` after it, in both
/// files. Of an output over [`EARLIER_LIMIT`], the end is cut off.
///
/// # Errors
///
/// Fails as [`create`] does.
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

/// The directory in `logs`, the directory of one run, for the files that the
/// check `step` writes. It is deleted with the logs.
pub(crate) fn check_dir(logs: &Path, step: &str) -> PathBuf {
    logs.join(format!("{step}.files"))
}

/// Creates the empty directory `path`, replacing that of an earlier start of the
/// check. It is accessible only by its owner.
///
/// # Errors
///
/// Fails if the directory cannot be created, or the earlier one cannot be deleted.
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

/// Creates the empty directory `path`, which only its owner can access, in place of an
/// earlier one.
fn create_empty_dir(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => DirBuilder::new().mode(0o700).create(path),
    }
}

/// The directory in `logs`, the directory of one run, for the files that the adapter of the
/// agent adds. It is deleted with the logs.
pub(crate) fn agent_files(logs: &Path) -> PathBuf {
    logs.join(format!("{}.files", Step::Agent.id()))
}

/// Writes `files`, each a name and its contents, into [`agent_files`] of `logs`, in place of
/// those of an earlier start. Only their owner can access them.
///
/// # Errors
///
/// Fails if a directory or a file cannot be written.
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

/// Opens a file for appending. On Linux, a process that opens
/// `/dev/stdout` gets its own offset in the file. Without append mode, it and
/// the other processes would overwrite each other's output.
fn open(path: &Path) -> io::Result<File> {
    private::file().append(true).open(path)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use nook_test_support::TempHome;

    use super::*;
    use crate::error::describe;

    /// Somebody who follows the log has printed its beginning, and goes on after it.
    #[tokio::test]
    async fn what_follows_in_a_log_has_room_and_the_settled_beginning_stays() {
        let home = TempHome::new();
        let logs = home.path();
        let line = "\n[nook: next]\n";
        let limit = usize::try_from(EARLIER_LIMIT).unwrap();
        let settled = usize::try_from(SETTLED).unwrap();
        // The error output of the earlier command just fits.
        for (stream, size) in [("stdout", 64 * 1024 * 1024), ("stderr", limit)] {
            let earlier: Vec<u8> = b"0123456".iter().copied().cycle().take(size).collect();
            fs::write(logs.join(format!("setup.{stream}")), earlier).unwrap();
        }

        let (files, trimmer) = go_on(logs, "setup", "next").unwrap();
        for mut file in &files {
            file.write_all(b"of the next command\n").unwrap();
        }
        trimmer.finish().await;

        let read = |stream: &str| fs::read(logs.join(format!("setup.{stream}"))).unwrap();
        let after = format!("{line}of the next command\n");
        let (stdout, stderr) = (read("stdout"), read("stderr"));
        let begins = |bytes: &[u8]| {
            let mut expected = b"0123456".iter().cycle();
            bytes.iter().all(|byte| Some(byte) == expected.next())
        };
        assert!(begins(&stdout[..settled]));
        let end = String::from_utf8_lossy(&stdout[settled..]).into_owned();
        assert_eq!(end, format!("{EARLIER_CUT}{after}"));
        assert!(EARLIER_CUT.contains(" 48 MiB "));
        assert_eq!(stdout.len() - after.len(), 48 * 1024 * 1024);
        assert!(begins(&stderr[..limit]));
        assert_eq!(String::from_utf8_lossy(&stderr[limit..]), after);
    }

    #[test]
    fn only_the_id_of_a_step_has_logs_and_they_are_those_of_the_task() {
        let stdout = |id| with_id(Path::new("/logs"), id).map(|files| files.stdout);
        for (id, file) in [
            ("setup", "/logs/setup.stdout"),
            ("agent", "/logs/agent.stdout"),
            ("teardown", "/logs/teardown.stdout"),
            ("check-12", "/logs/check-12.stdout"),
            ("run-2/agent", "/logs/run-2/agent.stdout"),
            ("run-30/check-1", "/logs/run-30/check-1.stdout"),
            ("pass-2/check-1", "/logs/pass-2/check-1.stdout"),
            ("run-2/pass-3/check-1", "/logs/run-2/pass-3/check-1.stdout"),
        ] {
            assert_eq!(stdout(id).as_deref(), Some(Path::new(file)), "{id}");
        }
        for id in [
            "",
            "other",
            "../8/agent",
            "/etc/passwd",
            "run-2/../agent",
            "run-../agent",
            "run-2",
            "check-",
            "check-1/../../x",
            "check-01",
            "check-+1",
            "run-1/agent",
            "run-02/agent",
            "pass-2",
            "pass-1/check-1",
            "pass-02/check-1",
            "pass-../check-1",
            "pass-2/../check-1",
            "pass-2/run-2/check-1",
            "pass-2/setup",
            "pass-2/agent",
            "run-2/pass-2/teardown",
        ] {
            assert_eq!(stdout(id), None, "{id}");
        }
    }

    #[test]
    fn the_first_run_keeps_the_log_directory_and_a_later_one_has_its_own() {
        let logs = Path::new("/n/logs/7");
        assert_eq!(run_dir(logs, 1), logs);
        assert_eq!(run_dir(logs, 2), Path::new("/n/logs/7/run-2"));
        assert_eq!(run_dir(logs, 10), Path::new("/n/logs/7/run-10"));
    }

    #[test]
    fn the_logs_of_a_later_pass_are_where_its_step_ids_say() {
        let run = Path::new("/n/logs/7/run-2");
        for (pass, step) in [(1, "check-1"), (2, "pass-2/check-1"), (3, "pass-3/check-1")] {
            assert_eq!(pass_step(pass, "check-1"), step);
            assert_eq!(pass_dir(run, pass).join("check-1"), run.join(step));
        }
    }

    #[test]
    fn step_ids_are_unique_across_runs() {
        let ids: Vec<String> = (1..=3)
            .flat_map(|run| [step_id(run, "agent"), step_id(run, &check_step(1))])
            .collect();
        assert_eq!(
            ids,
            [
                "agent",
                "check-1",
                "run-2/agent",
                "run-2/check-1",
                "run-3/agent",
                "run-3/check-1"
            ]
        );
    }

    #[test]
    fn the_directory_of_a_check_is_private_and_has_nothing_of_an_earlier_start() {
        let home = TempHome::new();
        let dir = home.path().join("check-1.files");
        for _ in 0..2 {
            create_check_dir(&dir).unwrap();
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
            let mode = fs::metadata(&dir).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
            fs::write(dir.join("left"), "").unwrap();
        }
    }

    #[test]
    fn what_cannot_be_deleted_for_the_directory_of_a_check_is_an_error_that_says_why() {
        let home = TempHome::new();
        let path = home.path().join("check-1.files");
        fs::write(&path, "not a directory").unwrap();

        let error = describe(&create_check_dir(&path).unwrap_err());

        let expected = format!(
            "could not create the empty directory {} for a check: Not a directory",
            path.display()
        );
        assert!(error.starts_with(&expected), "{error}");
    }
}
