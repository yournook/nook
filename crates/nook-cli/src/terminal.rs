//! Printing text that nook did not write.
//!
//! File names, branch names, and messages can come from an agent. A control
//! character in them could rewrite what the terminal shows, for example a Failed
//! as a Passed, so it is escaped. The same goes for the characters that change
//! the direction of the text after them.

use std::io::{self, IsTerminal, Read, StdoutLock, Write};
use std::mem;
use std::ops::ControlFlow;
use std::str;

use anyhow::Context;

/// Prints `text`, which must already be safe for a terminal. It is no error if
/// the reader of the output, such as `head`, has seen enough.
pub fn print(text: &str) -> anyhow::Result<()> {
    write(&mut io::stdout().lock(), text.as_bytes()).map(drop)
}

/// Writes `bytes`, or breaks if the reader has closed the output.
fn write(out: &mut impl Write, bytes: &[u8]) -> anyhow::Result<ControlFlow<()>> {
    match out.write_all(bytes).and_then(|()| out.flush()) {
        Ok(()) => Ok(ControlFlow::Continue(())),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(ControlFlow::Break(())),
        Err(error) => Err(error).context("could not write to the standard output"),
    }
}

/// Copies files that nook did not write to the standard output: escaped if that
/// is a terminal, and byte for byte if not.
pub struct Copier {
    out: StdoutLock<'static>,
    /// `None` if the output is not a terminal.
    escaper: Option<Escaper>,
}

impl Copier {
    pub fn new() -> Self {
        let out = io::stdout().lock();
        let escaper = out.is_terminal().then(Escaper::default);
        Self { out, escaper }
    }

    /// Copies `from` to its end, or breaks if the reader has closed the output.
    pub fn copy(&mut self, mut from: impl Read) -> anyhow::Result<ControlFlow<()>> {
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let read = match from.read(&mut buffer) {
                Ok(0) => return Ok(ControlFlow::Continue(())),
                Ok(read) => &buffer[..read],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error).context("could not read the file"),
            };
            let written = match &mut self.escaper {
                Some(escaper) => write(&mut self.out, escaper.escape(read).as_bytes())?,
                None => write(&mut self.out, read)?,
            };
            if written.is_break() {
                return Ok(written);
            }
        }
    }

    /// Writes what the last copy may have held back. Call it after that copy.
    pub fn finish(mut self) -> anyhow::Result<()> {
        let rest = self.escaper.map_or("", Escaper::finish);
        write(&mut self.out, rest.as_bytes()).map(drop)
    }
}

/// Escapes bytes that arrive in pieces, which can split a character.
#[derive(Default)]
struct Escaper {
    /// The beginning of a character whose other bytes have not arrived.
    incomplete: Vec<u8>,
}

impl Escaper {
    /// The text of `bytes` with its line breaks and tabs. Bytes that are not
    /// UTF-8 become U+FFFD.
    fn escape(&mut self, bytes: &[u8]) -> String {
        let mut input = mem::take(&mut self.incomplete);
        input.extend_from_slice(bytes);
        let mut text = String::new();
        let mut chunks = input.utf8_chunks().peekable();
        while let Some(chunk) = chunks.next() {
            for (index, part) in chunk.valid().split('\t').enumerate() {
                if index > 0 {
                    text.push('\t');
                }
                text += &lines(part);
            }
            let invalid = chunk.invalid();
            let can_continue =
                str::from_utf8(invalid).is_err_and(|error| error.error_len().is_none());
            if can_continue && chunks.peek().is_none() {
                self.incomplete = invalid.to_vec();
            } else if !invalid.is_empty() {
                text.push(char::REPLACEMENT_CHARACTER);
            }
        }
        text
    }

    /// The text of what is left when no more bytes come.
    fn finish(self) -> &'static str {
        if self.incomplete.is_empty() {
            ""
        } else {
            "\u{fffd}"
        }
    }
}

/// `text` on one line.
pub fn one_line(text: &str) -> String {
    escape(text.trim_end(), " ")
}

/// `text` with its line breaks.
pub fn lines(text: &str) -> String {
    escape(text, "\n")
}

fn escape(text: &str, newline: &str) -> String {
    let mut escaped = String::new();
    for char in text.chars() {
        match char {
            '\n' => escaped.push_str(newline),
            char if char.is_control() || changes_direction(char) => {
                escaped.extend(char.escape_unicode());
            }
            char => escaped.push(char),
        }
    }
    escaped
}

fn changes_direction(char: char) -> bool {
    matches!(
        char,
        '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

#[cfg(test)]
mod tests {
    use super::{Escaper, lines, one_line};

    #[test]
    fn text_cannot_control_the_terminal() {
        let text = "a\u{1b}[2Jb\u{202e}c\r\nd\n";
        assert_eq!(one_line(text), "a\\u{1b}[2Jb\\u{202e}c\\u{d} d");
        assert_eq!(lines(text), "a\\u{1b}[2Jb\\u{202e}c\\u{d}\nd\n");
    }

    #[test]
    fn bytes_that_arrive_in_pieces_are_escaped_as_one_text() {
        let bytes = b"a\tb\x1b[2J\xff \xe5\xa4\x89\n\xc2\x9b\xe5\xa4";
        let expected = "a\tb\\u{1b}[2J\u{fffd} \u{5909}\n\\u{9b}\u{fffd}";

        for size in 1..=bytes.len() {
            let mut escaper = Escaper::default();
            let mut text: String = bytes
                .chunks(size)
                .map(|piece| escaper.escape(piece))
                .collect();
            text += escaper.finish();
            assert_eq!(text, expected, "in pieces of {size}");
        }
    }

    #[test]
    fn other_text_stays_as_it_is() {
        assert_eq!(
            one_line("変更 e\u{301} 👩\u{200d}💻"),
            "変更 e\u{301} 👩\u{200d}💻"
        );
    }
}
