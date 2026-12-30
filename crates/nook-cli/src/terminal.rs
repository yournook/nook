//! Printing to the standard output, also text that nook did not write.

use std::io::{self, IsTerminal, Read, StdoutLock, Write};
use std::mem;
use std::ops::ControlFlow;
use std::str;

use anyhow::{Context, bail};
use nook_client::text::lines;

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

/// Asks whether to do what `says`, until there is an answer that Nook understands. Only `enter`
/// means yes if `is_default`.
pub fn confirm(says: &str, is_default: bool) -> anyhow::Result<bool> {
    if !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        bail!("changed nothing: this {says}, so without a terminal it needs `--yes`");
    }
    let answers = if is_default { "[Y/n]" } else { "[y/N]" };
    loop {
        print!("This {says}. Go on? {answers} ");
        io::stdout().flush()?;
        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 {
            bail!("changed nothing: the input ended without an answer");
        }
        match &*line.trim().to_lowercase() {
            "" => return Ok(is_default),
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => {}
        }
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

#[cfg(test)]
mod tests;
