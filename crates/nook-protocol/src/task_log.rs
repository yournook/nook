//! The names of the log files that hold the output of a task's processes, and which steps
//! failed.

use std::path::{Path, PathBuf};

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

/// The name of the logs of the `number`th check, from 1, within its run.
#[must_use]
pub fn check_step(number: usize) -> String {
    format!("check-{number}")
}

/// A step of a task, which has logs of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Setup,
    Agent,
    /// The check at this position, from 1.
    Check(usize),
    Teardown,
}

impl Step {
    /// The name of the logs of the step.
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

/// The log files of one step.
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

/// The logs of `step` in `logs`, the directory of one run.
#[must_use]
pub fn log_of(logs: &Path, step: Step) -> LogFiles {
    LogFiles {
        step,
        stdout: stream(logs, &step.id(), "stdout"),
        stderr: stream(logs, &step.id(), "stderr"),
    }
}

/// The logs that exist in `logs`, the directory of one run, in the order the
/// steps run.
#[must_use]
pub fn existing(logs: &Path) -> Vec<LogFiles> {
    let log_of = |step| log_of(logs, step);
    // One that cannot be looked up cannot be read either.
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
