//! The files that agents write, which grow without a limit and can be anything.

use std::cell::Cell;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead as _, BufReader, ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::time::Instant;

use rustix::fs::OFlags;
use serde::de::DeserializeOwned;

use crate::ReadLimit;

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

/// What is read of the files of one run. All of them share the limit, because an agent can make them
/// as large and as many as it likes.
#[derive(Debug)]
pub(crate) struct Reading {
    bytes: Cell<u64>,
    until: Instant,
    has_all: Cell<bool>,
}

impl Reading {
    pub(crate) fn within(limit: ReadLimit) -> Self {
        Self {
            bytes: Cell::new(limit.bytes),
            until: Instant::now() + limit.time,
            has_all: Cell::new(true),
        }
    }

    pub(crate) fn has_all(&self) -> bool {
        self.has_all.get()
    }

    /// Something that belongs to the run cannot be read.
    pub(crate) fn lack(&self) {
        self.has_all.set(false);
    }

    /// Whether the limit is not reached. What is left then is [lacking](Self::lack).
    pub(crate) fn goes_on(&self) -> bool {
        let is_late = { self.until.saturating_duration_since(Instant::now()) }.is_zero();
        let goes_on = self.bytes.get() > 0 && !is_late;
        if !goes_on {
            self.lack();
        }
        goes_on
    }

    /// Gives each line of a file to `take`, without those over [`LINE_LIMIT`]. There are none if
    /// `path` is gone or no file, which is then lacking.
    pub(crate) fn each_line(&self, path: &Path, take: impl FnMut(&[u8])) -> io::Result<()> {
        let opened = match open_file(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            opened => opened?,
        };
        let Some(file) = opened else {
            self.lack();
            return Ok(());
        };
        each_line_up_to(LINE_LIMIT, self.part(file), take)
    }

    /// `None` if the file has no first line of this form.
    pub(crate) fn first_line<T: DeserializeOwned>(&self, path: &Path) -> io::Result<Option<T>> {
        let Some(file) = open_file(path)? else {
            return Ok(None);
        };
        let mut line = Vec::new();
        BufReader::new(self.part(file))
            .take(LINE_LIMIT)
            .read_until(b'\n', &mut line)?;
        Ok(serde_json::from_slice(&line).ok())
    }

    fn part(&self, file: File) -> Part<'_> {
        Part {
            file,
            reading: self,
        }
    }
}

/// A file that ends where the limit is reached.
struct Part<'a> {
    file: File,
    reading: &'a Reading,
}

impl Read for Part<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if !self.reading.goes_on() {
            return Ok(0);
        }
        let left = self.reading.bytes.get();
        let length = usize::try_from(left).map_or(buffer.len(), |left| left.min(buffer.len()));
        let read = self.file.read(&mut buffer[..length])?;
        self.reading.bytes.set(left - read as u64);
        Ok(read)
    }
}

fn each_line_up_to(limit: u64, file: impl Read, mut take: impl FnMut(&[u8])) -> io::Result<()> {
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

#[cfg(test)]
mod tests;
