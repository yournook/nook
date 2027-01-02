//! The terminal of a program that runs somewhere else: what it printed, as rows that can be drawn,
//! and what it should get for a key, a paste, and the mouse. Nothing in it is trusted, so there is
//! no title, no sound, and no link. What it wants to have in the clipboard is only kept, and the app
//! decides whether the person copied it.

use std::collections::BTreeMap;
use std::ops::Range;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use nook_protocol::terminal::TerminalSize;
use nook_protocol::text::plain;
use unicode_segmentation::UnicodeSegmentation as _;
use vt100::{Callbacks, MouseProtocolMode, Parser, Screen};

pub mod keys;
pub(crate) mod look;

pub use look::{Colors, Rgb, Row, Run};

use keys::{Modifiers, Mouse};

/// How many rows stay that are no longer on the screen.
const SCROLLBACK: usize = 5000;

/// A place between two cells. The row is counted from the first one that the program printed, so it
/// stays the same while more is printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub row: usize,
    pub column: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub at: Place,
    /// As wide as the character that it is on.
    pub columns: u16,
}

/// What the parser does not keep itself.
#[derive(Default)]
struct Heard {
    /// How many rows are gone from the top of what can be scrolled to.
    gone: usize,
    copied: Option<String>,
}

impl Callbacks for Heard {
    fn on_scroll(&mut self, _: vt100::capture::RowContents<'_>, is_alternate: bool) {
        self.gone += usize::from(!is_alternate);
    }

    /// Keeps the first text. `targets` can name only another buffer than the clipboard. A request to
    /// read the clipboard gets no answer.
    fn copy_to_clipboard(&mut self, _: &mut Screen, targets: &[u8], data: &[u8]) {
        if self.copied.is_none()
            && (targets.is_empty() || targets.contains(&b'c'))
            && let Ok(bytes) = STANDARD.decode(data)
        {
            self.copied = String::from_utf8(bytes).ok();
        }
    }
}

pub struct Terminal {
    /// It is never scrolled back, except while a row is read.
    parser: Parser<Heard>,
}

impl Default for Terminal {
    fn default() -> Self {
        let TerminalSize { rows, cols } = TerminalSize::DEFAULT;
        let parser = Parser::new_with_callbacks(rows, cols, SCROLLBACK, Heard::default());
        Self { parser }
    }
}

impl Terminal {
    /// A character or an escape sequence can go on in the next bytes.
    pub fn print(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
    }

    /// The program draws for this size from now on.
    pub fn set_size(&mut self, size: TerminalSize) {
        self.parser.set_size(size.rows, size.cols);
    }

    #[must_use]
    pub fn size(&self) -> TerminalSize {
        let (rows, cols) = self.parser.screen().size();
        TerminalSize { rows, cols }
    }

    /// The numbers of the rows that are there: first those that have scrolled out, and then the
    /// screen.
    #[must_use]
    pub fn rows(&self) -> Range<usize> {
        let screen = self.parser.screen();
        let first = self.parser.callbacks().gone;
        first..first + screen.scrollback_len() + usize::from(screen.size().0.get())
    }

    /// The number of the first row of the screen.
    #[must_use]
    pub fn top(&self) -> usize {
        self.parser.callbacks().gone + self.parser.screen().scrollback_len()
    }

    /// `None` while the program hides it.
    #[must_use]
    pub fn cursor(&self) -> Option<Cursor> {
        let screen = self.parser.screen();
        let (row, column) = screen.cursor_position();
        let is_wide = screen.cell(row, column).is_some_and(vt100::Cell::is_wide);
        let at = Place {
            row: self.top() + usize::from(row),
            column,
        };
        (!screen.hide_cursor()).then_some(Cursor {
            at,
            columns: if is_wide { 2 } else { 1 },
        })
    }

    /// Whether the program wants to know of the mouse. The wheel is for it then.
    #[must_use]
    pub fn takes_mouse(&self) -> bool {
        self.parser.screen().mouse_protocol_mode() != MouseProtocolMode::None
    }

    /// What the program wrote to the clipboard since this was asked last.
    pub fn take_copied(&mut self) -> Option<String> {
        let copied = self.parser.callbacks_mut().copied.take();
        copied.map(|text| plain(&text))
    }

    /// The bytes for a key, as [`keys::key`] says it.
    #[must_use]
    pub fn key(&self, name: &str, modifiers: Modifiers) -> Option<Vec<u8>> {
        keys::key(name, modifiers, self.parser.screen())
    }

    /// The bytes for a text that comes at once.
    #[must_use]
    pub fn paste(&self, text: &str) -> Vec<u8> {
        keys::paste(text, self.parser.screen())
    }

    /// The bytes for the mouse in a cell of the screen. `None` if the program did not ask for it.
    #[must_use]
    pub fn mouse(
        &self,
        event: Mouse,
        modifiers: Modifiers,
        (column, row): (u16, u16),
    ) -> Option<Vec<u8>> {
        let TerminalSize { rows, cols } = self.size();
        let cell = (column.min(cols.get() - 1), row.min(rows.get() - 1));
        keys::mouse(event, modifiers, cell, self.parser.screen())
    }

    /// With what a person sees of the row. `None` if it is not there.
    fn read<T>(&mut self, row: usize, see: impl FnOnce(&Screen, u16) -> T) -> Option<T> {
        let first = self.parser.callbacks().gone;
        let screen = self.parser.screen_mut();
        let back = screen.scrollback_len();
        let at = row.checked_sub(first)?;
        screen.set_scrollback(back.saturating_sub(at));
        let shown = u16::try_from(at.saturating_sub(back)).ok();
        let shown = shown.filter(|shown| *shown < screen.size().0.get());
        let seen = shown.map(|shown| see(screen, shown));
        screen.set_scrollback(0);
        seen
    }

    #[must_use]
    pub fn row(&mut self, row: usize, colors: &Colors) -> Option<Row> {
        self.read(row, |screen, at| look::row(screen, at, colors))
    }

    /// The word at a place, or what is there instead of one.
    #[must_use]
    pub fn word_at(&mut self, at: Place) -> (Place, Place) {
        let cells = self.read(at.row, cells_of).unwrap_or_default();
        let (mut text, mut starts) = (String::new(), Vec::new());
        for (column, cell) in &cells {
            starts.push((text.len(), *column));
            text.push_str(cell);
        }
        let touched = starts.iter().rev().find(|(_, start)| *start <= at.column);
        let offset = touched.map_or(0, |(offset, _)| *offset);
        let mut word = 0..0;
        for (start, part) in text.split_word_bound_indices() {
            word = start..start + part.len();
            if offset < word.end {
                break;
            }
        }
        let place = |offset| Place {
            column: { starts.iter() }
                .find(|(start, _)| *start >= offset)
                .map_or(u16::MAX, |(_, column)| *column),
            ..at
        };
        (place(word.start), place(word.end))
    }

    /// What stands between two places. A line that the terminal broke is one line.
    #[must_use]
    pub fn text(&mut self, from: Place, to: Place) -> String {
        let (from, to) = (from.min(to), from.max(to));
        let mut text = String::new();
        let rows = self.rows();
        for row in from.row.max(rows.start)..=to.row.min(rows.end - 1) {
            let columns = columns_of(from, to, row);
            let read = self.read(row, |screen, at| {
                (cells_of(screen, at), screen.row_wrapped(at))
            });
            let (cells, goes_on) = read.unwrap_or_default();
            let cells = cells.iter().filter(|(column, _)| columns.contains(column));
            let line: String = cells.map(|(_, cell)| cell.as_str()).collect();
            let is_last = row == to.row;
            if goes_on && !is_last {
                text.push_str(&line);
            } else {
                text.push_str(line.trim_end());
                text.push_str(if is_last { "" } else { "\n" });
            }
        }
        plain(&text)
    }
}

/// The columns of the row between two places, of which `from` is the first.
#[must_use]
pub fn columns_of(from: Place, to: Place, row: usize) -> Range<u16> {
    if !(from.row..=to.row).contains(&row) {
        return 0..0;
    }
    let start = if row == from.row { from.column } else { 0 };
    let end = if row == to.row { to.column } else { u16::MAX };
    start..end
}

/// With the column in which each begins. An empty cell is a space.
fn cells_of(screen: &Screen, row: u16) -> Vec<(u16, String)> {
    let cells = (0..screen.size().1.get()).filter_map(|column| {
        let cell = screen.cell(row, column)?;
        (!cell.is_wide_continuation()).then(|| (column, look::text_of(cell)))
    });
    cells.collect()
}

/// What a screen shows of a terminal, so that it gets only the rows that are new to it.
#[derive(Default)]
pub struct Viewed {
    rows: BTreeMap<usize, Row>,
}

impl Viewed {
    /// The rows of the `range` that look different from when they were asked for last, or that were
    /// not in the last range. The screen forgets the others.
    pub fn news(
        &mut self,
        terminal: &mut Terminal,
        range: Range<usize>,
        colors: &Colors,
    ) -> Vec<(usize, Row)> {
        let rows = terminal.rows();
        let range = range.start.max(rows.start)..range.end.min(rows.end);
        self.rows.retain(|row, _| range.contains(row));
        let mut news = Vec::new();
        for number in range {
            let Some(row) = terminal.row(number, colors) else {
                continue;
            };
            if self.rows.get(&number) != Some(&row) {
                self.rows.insert(number, row.clone());
                news.push((number, row));
            }
        }
        news
    }
}

#[cfg(test)]
mod tests;
