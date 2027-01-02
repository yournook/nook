//! The screen of a shell as its clients have it, so that its recording can begin anew. A shell runs
//! for days, and must not end because its recording is full.

use std::fmt::Write as _;

use nook_protocol::terminal::TerminalSize;
use vt100::{Callbacks, Parser, Screen};

/// How many of the lines that scrolled away a new recording begins with.
const LINES: usize = 1000;

#[derive(Default)]
struct Answers(Vec<u8>);

/// What a program asks of its terminal. Only this screen answers, because a client gets the
/// questions of the whole recording each time that it comes.
impl Callbacks for Answers {
    fn unhandled_csi(
        &mut self,
        screen: &mut Screen,
        first: Option<u8>,
        _second: Option<u8>,
        params: &[&[u16]],
        command: char,
    ) {
        let number = params.first().and_then(|it| it.first()).copied();
        match (first, command, number.unwrap_or_default()) {
            // What it is: a VT100 with colors, as most of them say. `fish` waits for this.
            (None, 'c', 0) => self.0.extend(b"\x1b[?1;2c"),
            (None, 'n', 5) => self.0.extend(b"\x1b[0n"),
            (None, 'n', 6) => {
                let (row, col) = screen.cursor_position();
                let (_, cols) = screen.size();
                let col = (col + 1).min(cols.get());
                let at = format!("\x1b[{};{col}R", row + 1);
                self.0.extend(at.into_bytes());
            }
            _ => {}
        }
    }
}

pub(super) struct Mirror {
    parser: Parser<Answers>,
    place: Place,
}

impl Mirror {
    pub(super) fn new(TerminalSize { rows, cols }: TerminalSize) -> Self {
        Self {
            parser: Parser::new_with_callbacks(rows, cols, LINES, Answers::default()),
            place: Place::Text,
        }
    }

    /// Returns what the terminal answers.
    pub(super) fn print(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.parser.process(bytes);
        self.place = { bytes.iter() }.fold(self.place, |place, &byte| place.after(byte));
        std::mem::take(&mut self.parser.callbacks_mut().0)
    }

    pub(super) fn resize(&mut self, TerminalSize { rows, cols }: TerminalSize) {
        self.parser.screen_mut().set_size(rows, cols);
    }

    pub(super) fn size(&self) -> TerminalSize {
        let (rows, cols) = self.parser.screen().size();
        TerminalSize { rows, cols }
    }

    /// Whether the output can be cut here: no character and no escape sequence is open.
    pub(super) fn is_between(&self) -> bool {
        self.place == Place::Text
    }

    /// What makes an empty terminal of this size the same as this one. An editor hides the lines
    /// above the screen of the shell, so they are gone if it is open now.
    pub(super) fn drawn(&self) -> String {
        let screen = self.parser.screen();
        let mut out = "\x1bc".to_owned();
        scrolled_away(&mut out, screen);
        if screen.alternate_screen() {
            grid(&mut out, &after(screen, "\x1b[?47l"));
            out += "\x1b[?47h";
        }
        grid(&mut out, screen);
        out += &screen.input_mode_formatted();
        out
    }
}

/// Where a stream of output is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Text,
    /// In a character, which has so many more bytes.
    Character(u8),
    Escape,
    Sequence,
    /// A title or something else that goes on until its end is there.
    String,
}

impl Place {
    fn after(self, byte: u8) -> Self {
        match (self, byte) {
            (_, 0x1b) => Self::Escape,
            // The first two cancel everything.
            (_, 0x18 | 0x1a) | (Self::String, 0x07) | (Self::Sequence, 0x40..=0x7e) => Self::Text,
            (Self::Escape, b'[') => Self::Sequence,
            (Self::Escape, b']' | b'P' | b'X' | b'^' | b'_') => Self::String,
            (Self::Escape, 0x20..=0x2f) | (Self::Sequence | Self::String, _) => self,
            (Self::Escape, _) => Self::Text,
            (Self::Character(more @ 2..), 0x80..=0xbf) => Self::Character(more - 1),
            (_, 0xc2..=0xdf) => Self::Character(1),
            (_, 0xe0..=0xef) => Self::Character(2),
            (_, 0xf0..=0xf4) => Self::Character(3),
            _ => Self::Text,
        }
    }
}

/// `screen` after some more output. It says nothing of some modes, so this tries them out.
fn after(screen: &Screen, output: &str) -> Screen {
    let (rows, cols) = screen.size();
    let mut parser = Parser::new(rows, cols, 0);
    *parser.screen_mut() = screen.clone();
    parser.process(output.as_bytes());
    parser.screen().clone()
}

/// Leaves an empty screen with these lines above it.
fn scrolled_away(out: &mut String, screen: &Screen) {
    let mut screen = screen.clone();
    let (rows, cols) = screen.size();
    let lines = screen.scrollback_len();
    for above in (1..=lines).rev() {
        screen.set_scrollback(above);
        let first = screen.rows_formatted(0, cols.get()).next();
        let _ = write!(out, "\x1b[m{}\r\n", first.unwrap_or_default());
    }
    if lines > 0 {
        *out += "\x1b[m";
        *out += &"\r\n".repeat(usize::from(rows.get()) - 1);
    }
}

fn grid(out: &mut String, screen: &Screen) {
    *out += &screen.contents_formatted();
    let (top, bottom) = region(screen);
    let (rows, _) = screen.size();
    if (top, bottom) != (0, rows.get() - 1) {
        let _ = write!(out, "\x1b[{};{}r", top + 1, bottom + 1);
    }
    // The cursor that a program has saved.
    go_to_cursor(out, &after(screen, "\x1b8"), top);
    *out += "\x1b7";
    go_to_cursor(out, screen, top);
}

/// The first and the last row that scroll.
fn region(screen: &Screen) -> (u16, u16) {
    let row_after = |output| after(screen, output).cursor_position().0;
    (row_after("\x1b[?6h"), row_after("\x1b[?6h\x1b[9999H"))
}

fn go_to_cursor(out: &mut String, screen: &Screen, top: u16) {
    let counts_from_region = after(screen, "\x1b[2r\x1b[H").cursor_position().0 == 1;
    if counts_from_region {
        let (row, col) = screen.cursor_position();
        let row = row.saturating_sub(top);
        let _ = write!(out, "\x1b[?6h\x1b[{};{}H", row + 1, col + 1);
    } else {
        // At the end of a row, this prints its last character again, with the colors of now.
        *out += "\x1b[?6l\x1b[m";
        *out += &screen.cursor_state_formatted();
    }
    *out += &screen.attributes_formatted();
}

#[cfg(test)]
mod tests;
