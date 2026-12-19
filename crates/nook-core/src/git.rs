//! Running git as a subprocess.

use std::path::Path;
use std::process::{Command, Output};

use crate::Error;

/// Variables that would make git use a repository other than the one `-C`
/// points to, when inherited from the environment.
const GIT_LOCATION_VARS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
];

/// Runs git in `repo` and returns its output whatever its exit status.
///
/// Git's messages are kept untranslated so that callers can recognize them
/// and so that the details nook reports are in one language.
///
/// # Errors
///
/// Returns [`Error::Git`] only if git cannot be started.
pub(crate) fn run(repo: &Path, args: &[&str]) -> Result<Output, Error> {
    let mut command = command(repo);
    command.args(args);
    start(args, command)
}

/// Git in `dir`, without its arguments.
pub(crate) fn command(dir: &Path) -> Command {
    let mut command = Command::new("git");
    for var in GIT_LOCATION_VARS {
        command.env_remove(var);
    }
    command
        .env("LC_ALL", "C")
        // Objects are what their hash says, whatever `refs/replace` and
        // `info/grafts` put in their place.
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_GRAFT_FILE", "/dev/null")
        .arg("-C")
        .arg(dir)
        // A program from the configuration of the repository, which would run
        // outside the process group of any task.
        .args(["-c", "core.fsmonitor=false"]);
    command
}

fn start(args: &[&str], mut command: Command) -> Result<Output, Error> {
    command.output().map_err(|error| Error::Git {
        command: args.join(" "),
        detail: error.to_string(),
    })
}

/// Runs git in `repo`. Returns `None` when git exits with status 1, which the
/// commands used here reserve for "not found".
pub(crate) fn git(repo: &Path, args: &[&str]) -> Result<Option<Vec<u8>>, Error> {
    let mut command = command(repo);
    command.args(args);
    found(args, command)
}

/// Runs `command`, which is git with `args`, with the result of [`git`].
pub(crate) fn found(args: &[&str], command: Command) -> Result<Option<Vec<u8>>, Error> {
    let output = start(args, command)?;
    if output.status.success() {
        Ok(Some(output.stdout))
    } else if output.status.code() == Some(1) {
        Ok(None)
    } else {
        Err(failure(args, &output.stderr))
    }
}

/// Like [`git`], but returns the trimmed output and treats empty output as "not found".
pub(crate) fn git_line(repo: &Path, args: &[&str]) -> Result<Option<String>, Error> {
    Ok(git(repo, args)?
        .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned())
        .filter(|line| !line.is_empty()))
}

/// Runs git in `dir` and returns its standard output.
pub(crate) fn run_git(dir: &Path, args: &[&str]) -> Result<String, Error> {
    let mut command = command(dir);
    command.args(args);
    output_of(args, command)
}

/// Runs `command`, which is git with `args`, with the result of [`run_git`].
pub(crate) fn output_of(args: &[&str], command: Command) -> Result<String, Error> {
    bytes_of(args, command).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// Like [`output_of`], but keeps output that is not UTF-8 as it is.
pub(crate) fn bytes_of(args: &[&str], command: Command) -> Result<Vec<u8>, Error> {
    let output = start(args, command)?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(failure(args, &output.stderr))
    }
}

pub(crate) fn failure(args: &[&str], stderr: &[u8]) -> Error {
    Error::Git {
        command: args.join(" "),
        detail: String::from_utf8_lossy(stderr).trim().to_owned(),
    }
}

/// The path in a record of `git status --porcelain -z`, if it is untracked.
pub(crate) fn untracked_path(record: &str) -> Option<&Path> {
    record.strip_prefix("?? ").map(Path::new)
}
