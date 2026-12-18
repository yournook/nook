//! The log files that hold the output of a task's processes.
//!
//! Each process writes its standard output and standard error straight to two
//! files in the task's log directory, so nothing decodes or reorders the bytes,
//! and what was written is kept when the daemon crashes.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

use tokio::process::Command;

use crate::Error;

/// Sends the standard output and error of `command` to `<name>.stdout` and
/// `<name>.stderr` in `logs`, replacing what an earlier run wrote. The directory
/// is created if needed. It and the files are accessible only by their owner.
///
/// # Errors
///
/// Returns [`Error::OpenTaskLog`] if the directory or a file cannot be created.
pub(crate) fn redirect(command: &mut Command, logs: &Path, name: &str) -> Result<(), Error> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(logs)
        .map_err(|source| Error::OpenTaskLog {
            path: logs.to_path_buf(),
            source,
        })?;
    let open = |stream: &str| {
        let path = logs.join(format!("{name}.{stream}"));
        open(&path).map_err(|source| Error::OpenTaskLog { path, source })
    };
    command.stdout(open("stdout")?).stderr(open("stderr")?);
    Ok(())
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
