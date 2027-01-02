//! Reads the record that an agent writes of its conversation, while it grows.
//!
//! No system tells of that without one more dependency, and a look at the length of a file costs
//! next to nothing.

use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::PathBuf;
use std::time::Duration;

use tokio::task::spawn_blocking;

use crate::run::resume::record::open;

pub(super) const LOOK_AGAIN: Duration = Duration::from_millis(250);

/// A long conversation with pictures has a record of hundreds of megabytes. Its end is enough.
pub(super) const END: u64 = 16 << 20;

/// At a time, so that the daemon never holds more of a record than this and a line.
const PART: u64 = 4 << 20;

const LINE_LIMIT: usize = 32 << 20;

#[derive(Debug, Default)]
pub(super) struct Tail {
    path: PathBuf,
    /// `None` before the first look, which begins [`END`] before the end of the record.
    at: Option<u64>,
    /// What was read of a line that goes on.
    begun: Vec<u8>,
    skips: Option<Skips>,
}

/// Why the line that goes on is not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Skips {
    /// It is not known how it began.
    Beginning,
    TooLong,
}

#[derive(Debug, Default)]
pub(super) struct News {
    pub(super) lines: Vec<Line>,
    /// Whether there is more to read at once.
    pub(super) goes_on: bool,
    /// Whether the record is shorter now, so it begins again as another one.
    pub(super) is_other: bool,
    /// Whether the first look left out how the record begins.
    pub(super) is_cut: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Line {
    /// `None` if it is too long.
    pub(super) text: Option<Vec<u8>>,
    /// Where it ends in the record.
    pub(super) end: u64,
}

impl Tail {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            path,
            ..Self::default()
        }
    }

    /// With the lines of the last megabytes before `at`.
    pub(super) fn around(path: PathBuf, at: u64) -> Self {
        let at = at.saturating_sub(PART);
        Self {
            path,
            at: Some(at),
            begun: Vec::new(),
            skips: (at > 0).then_some(Skips::Beginning),
        }
    }

    /// Nothing if the record is not there yet or cannot be read. To cancel this is to read no
    /// more.
    pub(super) async fn read_new(&mut self) -> News {
        let mut tail = std::mem::take(self);
        let read = spawn_blocking(move || {
            let news = tail.read().unwrap_or_default();
            (tail, news)
        });
        let (tail, news) = read.await.expect("reading a file does not panic");
        *self = tail;
        news
    }

    fn read(&mut self) -> io::Result<News> {
        let mut news = News::default();
        let Some(mut file) = open(&self.path)? else {
            return Ok(news);
        };
        let len = file.metadata()?.len();
        let mut at = self.at.unwrap_or_else(|| {
            let start = len.saturating_sub(END);
            self.skips = (start > 0).then_some(Skips::Beginning);
            news.is_cut = start > 0;
            start
        });
        if len < at {
            (at, self.skips) = (0, None);
            self.begun.clear();
            news.is_other = true;
        }
        file.seek(SeekFrom::Start(at))?;
        let mut part = Vec::new();
        file.take(PART).read_to_end(&mut part)?;
        for piece in part.split_inclusive(|&byte| byte == b'\n') {
            at += piece.len() as u64;
            let (piece, is_whole) = match piece.strip_suffix(b"\n") {
                Some(piece) => (piece, true),
                None => (piece, false),
            };
            if self.begun.len() + piece.len() > LINE_LIMIT {
                self.skips = Some(Skips::TooLong);
                self.begun = Vec::new();
            }
            if self.skips.is_none() {
                self.begun.extend_from_slice(piece);
            }
            if is_whole {
                let text = std::mem::take(&mut self.begun);
                match self.skips.take() {
                    None => news.lines.push(Line {
                        text: Some(text),
                        end: at,
                    }),
                    Some(Skips::TooLong) => news.lines.push(Line {
                        text: None,
                        end: at,
                    }),
                    Some(Skips::Beginning) => {}
                }
            }
        }
        self.at = Some(at);
        news.goes_on = part.len() as u64 == PART;
        Ok(news)
    }
}

#[cfg(test)]
mod tests;
