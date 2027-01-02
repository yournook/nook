//! The files that agents write, which grow without a limit and can be anything.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead as _, BufReader, ErrorKind, Read as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use rustix::fs::OFlags;
use serde::de::DeserializeOwned;

/// In bytes. Only what a command printed makes a line this long.
const LINE_LIMIT: u64 = 16 * 1024 * 1024;

/// `None` if it is no file. The agent chose the path, and opening a pipe would wait for a writer.
pub fn open_file(path: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(OFlags::NONBLOCK.bits().cast_signed())
        .open(path)?;
    let is_file = file.metadata()?.is_file();
    Ok(is_file.then_some(file))
}

/// Gives each line of a file to `take`, without those over [`LINE_LIMIT`]. There are none if
/// `path` is gone or no file.
pub(crate) fn each_line(path: &Path, take: impl FnMut(&[u8])) -> io::Result<()> {
    let opened = match open_file(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        opened => opened?,
    };
    opened.map_or(Ok(()), |file| each_line_up_to(LINE_LIMIT, file, take))
}

fn each_line_up_to(limit: u64, file: File, mut take: impl FnMut(&[u8])) -> io::Result<()> {
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut is_rest = false;
    loop {
        line.clear();
        if { &mut reader }.take(limit).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let is_cut = line.len() as u64 == limit && !line.ends_with(b"\n");
        if !is_cut && !is_rest {
            take(&line);
        }
        is_rest = is_cut;
    }
}

/// `None` if the file has no first line of this form.
pub(crate) fn first_line<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let Some(file) = open_file(path)? else {
        return Ok(None);
    };
    let mut line = Vec::new();
    BufReader::new(file)
        .take(LINE_LIMIT)
        .read_until(b'\n', &mut line)?;
    Ok(serde_json::from_slice(&line).ok())
}

#[cfg(test)]
mod tests;
