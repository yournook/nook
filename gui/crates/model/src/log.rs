//! A log on the screen, also of a step that still writes it.

use std::collections::VecDeque;

use nook_protocol::task_text::Stream;

use crate::ask::{Answer, LogPiece};
use crate::clean;
use crate::machine::Machine;
use crate::snapshot::TaskKey;

/// Why something failed is at the end, and the whole log is a file on the computer.
pub const MOST_LINES: usize = 4_000;

/// Each [`read`](Self::read) asks only for what is new.
#[derive(Debug)]
pub struct GrowingLog {
    step: String,
    streams: [(Stream, Tail); 2],
}

/// The end of one stream.
#[derive(Debug, Default)]
pub struct Tail {
    /// How many bytes of it were read.
    from: u64,
    /// The last line, if it can still go on.
    rest: Vec<u8>,
    lines: VecDeque<String>,
    left_out: usize,
}

impl GrowingLog {
    /// The `step` is from [`StepLog`](nook_protocol::status::StepLog).
    #[must_use]
    pub fn new(step: &str) -> Self {
        Self {
            step: step.to_owned(),
            streams: [
                (Stream::Stdout, Tail::default()),
                (Stream::Stderr, Tail::default()),
            ],
        }
    }

    /// Returns whether something is new. After a failure, it goes on where it was.
    pub fn read(&mut self, machine: &Machine, key: &TaskKey) -> Answer<bool> {
        let mut is_new = false;
        for (stream, tail) in &mut self.streams {
            is_new |= tail.take(machine.log(key, &self.step, *stream, tail.from)?);
        }
        Ok(is_new)
    }

    /// Without those that printed nothing.
    pub fn streams(&self) -> impl Iterator<Item = (Stream, &Tail)> {
        let streams = self.streams.iter().map(|(stream, tail)| (*stream, tail));
        streams.filter(|(_, tail)| tail.from > 0)
    }
}

impl Tail {
    fn take(&mut self, piece: LogPiece) -> bool {
        if piece.restarts {
            *self = Self::default();
        } else if piece.bytes.is_empty() {
            return false;
        }
        self.from += piece.bytes.len() as u64;
        self.rest.extend(piece.bytes);
        let whole = self.rest.iter().rposition(|&byte| byte == b'\n');
        let rest = self.rest.split_off(whole.map_or(0, |at| at + 1));
        self.lines.extend(clean::log(&self.rest));
        self.rest = rest;
        let too_many = self.lines.len().saturating_sub(MOST_LINES);
        self.lines.drain(..too_many);
        self.left_out += too_many;
        true
    }

    /// How many lines before [`lines`](Self::lines) are left out.
    #[must_use]
    pub fn left_out(&self) -> usize {
        self.left_out
    }

    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let whole = self.lines.iter().cloned();
        whole.chain(clean::log(&self.rest)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(text: &str) -> LogPiece {
        LogPiece {
            restarts: false,
            bytes: text.as_bytes().to_vec(),
        }
    }

    #[test]
    fn a_line_that_comes_in_two_pieces_is_one_line() {
        let mut tail = Tail::default();
        assert!(tail.take(piece("one\ntw")));
        assert_eq!(tail.lines(), ["one", "tw"]);
        assert!(!tail.take(piece("")));
        assert!(tail.take(piece("o\n")));
        assert_eq!(tail.lines(), ["one", "two"]);
        assert_eq!(tail.from, 8);
    }

    #[test]
    fn only_the_end_is_kept_and_what_is_left_out_is_counted() {
        let mut tail = Tail::default();
        for line in 0..MOST_LINES + 3 {
            tail.take(piece(&format!("{line}\n")));
        }
        let lines = tail.lines();
        assert_eq!((lines.len(), tail.left_out()), (MOST_LINES, 3));
        assert_eq!(lines[0], "3");
    }

    #[test]
    fn a_log_that_begins_again_replaces_what_was_read() {
        let mut tail = Tail::default();
        tail.take(piece("old\nold"));
        tail.take(LogPiece {
            restarts: true,
            bytes: b"new\n".to_vec(),
        });
        assert_eq!((tail.lines(), tail.from), (vec!["new".to_owned()], 4));
    }
}
