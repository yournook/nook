//! A field that the user types text in, in any language.
//!
//! The cursor and every edit go by grapheme cluster, which is what a person
//! takes for one character: a letter of Thai with its vowel signs or a family
//! emoji is one step, although it is several code points.

use std::ops::Range;

use nook_protocol::text::plain;

use crate::canvas::Canvas;
use crate::text::{break_between_words, width};
use crate::theme::{Hue, Theme};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use unicode_segmentation::UnicodeSegmentation;

/// What a tab looks like in a field.
const TAB: &str = "    ";

/// How much text a field takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// One line. A line break in pasted text becomes a space.
    Line,
    /// Any number of lines.
    Lines,
}

/// What a key means for the one who opened the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Typed {
    /// The user goes on typing.
    Editing,
    /// The text is complete.
    Send,
    /// The user does not want the field.
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Field {
    /// It has no control character but `\n` and `\t`, and neither in a field of
    /// one line.
    text: String,
    /// The byte of `text` before which the next typed text goes. The code points
    /// of a cluster come one by one, and the first ones can join what follows,
    /// so after typing it can be inside a cluster. [`Field::cursor`] never is.
    at: usize,
    kind: Kind,
    /// How many columns the rows had when the field was last drawn.
    columns: usize,
    /// The first row that was shown.
    first: usize,
}

impl Field {
    /// An empty field for one line.
    pub(crate) fn line() -> Self {
        Self::new(Kind::Line)
    }

    /// An empty field for several lines.
    pub(crate) fn lines() -> Self {
        Self::new(Kind::Lines)
    }

    fn new(kind: Kind) -> Self {
        Self {
            text: String::new(),
            at: 0,
            kind,
            columns: usize::MAX,
            first: 0,
        }
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// The same with `text` in it, and the cursor after that.
    pub(crate) fn with(mut self, text: &str) -> Self {
        self.insert(text);
        self
    }

    /// Does what a key asks for. Only `enter` alone sends.
    pub(crate) fn key(&mut self, key: KeyEvent) -> Typed {
        let control = key.modifiers == KeyModifiers::CONTROL;
        let alt = key.modifiers == KeyModifiers::ALT;
        let by_word = control || alt;
        match key.code {
            KeyCode::Esc => return Typed::Close,
            KeyCode::Enter if key.modifiers.is_empty() => return Typed::Send,
            KeyCode::Enter => self.new_line(),
            KeyCode::Char('j') if control => self.new_line(),

            KeyCode::Left if by_word => self.at = self.word_before(self.cursor()),
            KeyCode::Right if by_word => self.at = self.word_after(self.cursor()),
            // What a terminal on macOS sends for option and an arrow.
            KeyCode::Char('b') if alt => self.at = self.word_before(self.cursor()),
            KeyCode::Char('f') if alt => self.at = self.word_after(self.cursor()),
            KeyCode::Left => self.at = self.cluster_before(self.cursor()),
            KeyCode::Right => self.at = self.cluster_after(self.cursor()),
            KeyCode::Up => self.vertically(false),
            KeyCode::Down => self.vertically(true),
            KeyCode::Home => self.at = self.line_start(self.cursor()),
            KeyCode::End => self.at = self.line_end(self.cursor()),
            KeyCode::Char('a') if control => self.at = self.line_start(self.cursor()),
            KeyCode::Char('e') if control => self.at = self.line_end(self.cursor()),

            KeyCode::Backspace if by_word => self.delete(self.word_before(self.at)..self.at),
            KeyCode::Char('w') if control => self.delete(self.word_before(self.at)..self.at),
            KeyCode::Char('u') if control => self.delete(self.line_start(self.at)..self.at),
            KeyCode::Backspace => self.delete(self.cluster_before(self.at)..self.at),
            // What some terminals send for backspace.
            KeyCode::Char('h') if control => self.delete(self.cluster_before(self.at)..self.at),
            KeyCode::Delete => {
                let cursor = self.cursor();
                self.delete(cursor..self.cluster_after(cursor));
            }

            KeyCode::Char(char) if key.modifiers.difference(KeyModifiers::SHIFT).is_empty() => {
                self.insert(char.encode_utf8(&mut [0; 4]));
            }
            _ => {}
        }
        Typed::Editing
    }

    /// Puts text in at the cursor, without what could control a terminal. It
    /// never sends, whatever the text is.
    pub(crate) fn insert(&mut self, raw: &str) {
        let mut text = plain(raw);
        if self.kind == Kind::Line {
            text = text.replace(['\n', '\t'], " ");
        }
        self.text.insert_str(self.at, &text);
        self.at += text.len();
    }

    /// Puts text in at the end, like [`Field::insert`], and leaves the cursor where it is.
    pub(crate) fn append(&mut self, raw: &str) {
        let at = std::mem::replace(&mut self.at, self.text.len());
        self.insert(raw);
        self.at = at;
    }

    fn new_line(&mut self) {
        if self.kind != Kind::Line {
            self.insert("\n");
        }
    }

    fn delete(&mut self, range: Range<usize>) {
        let start = range.start;
        self.text.replace_range(range, "");
        // What was before and after can be one cluster now.
        self.at = self.boundary_from(start);
    }

    /// Where the cursor is shown and moves from: between two clusters, or at an
    /// end.
    fn cursor(&self) -> usize {
        self.boundary_from(self.at)
    }

    /// The first boundary of a cluster that is not before `at`.
    fn boundary_from(&self, at: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .find(|&index| index >= at)
            .unwrap_or(self.text.len())
    }

    fn cluster_before(&self, from: usize) -> usize {
        self.text[..from]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(index, _)| index)
    }

    fn cluster_after(&self, from: usize) -> usize {
        self.text[from..]
            .graphemes(true)
            .next()
            .map_or(from, |cluster| from + cluster.len())
    }

    /// The start of the word before `from`. The spaces between belong to
    /// it. A word is what Unicode takes for one, which in a language without
    /// spaces can be a single character.
    fn word_before(&self, from: usize) -> usize {
        let start = self.text[..from]
            .split_word_bound_indices()
            .rev()
            .find(|(_, word)| !word.trim().is_empty())
            .map_or(0, |(index, _)| index);
        self.text
            .grapheme_indices(true)
            .map(|(index, _)| index)
            .take_while(|&index| index <= start)
            .last()
            .unwrap_or(0)
    }

    /// The end of the word after `from`.
    fn word_after(&self, from: usize) -> usize {
        let end = self.text[from..]
            .split_word_bound_indices()
            .find(|(_, word)| !word.trim().is_empty())
            .map_or(self.text.len(), |(index, word)| from + index + word.len());
        self.boundary_from(end)
    }

    fn line_start(&self, from: usize) -> usize {
        self.text[..from].rfind('\n').map_or(0, |index| index + 1)
    }

    fn line_end(&self, from: usize) -> usize {
        self.text[from..]
            .find('\n')
            .map_or(self.text.len(), |index| from + index)
    }

    /// Moves the cursor one row up or down, as the rows were last drawn.
    fn vertically(&mut self, down: bool) {
        if self.kind == Kind::Line {
            return;
        }
        let (rows, (from, column)) = self.layout(self.columns);
        let target = if down { from + 1 } else { from.wrapping_sub(1) };
        let Some(row) = rows.get(target).cloned() else {
            return;
        };
        // The end of a row that goes on is the start of the next one.
        let goes_on = rows
            .get(target + 1)
            .is_some_and(|next| next.start == row.end);
        let mut at = row.start;
        let mut used = 0;
        for cluster in self.text[row.clone()].graphemes(true) {
            used += width(&shown(cluster));
            let end = at + cluster.len();
            if used > column || (goes_on && end == row.end) {
                break;
            }
            at = end;
        }
        self.at = at;
    }

    /// The parts of the text that are each on one row of `columns` columns. They are
    /// broken between words, and the spaces at a break hang after their row.
    fn rows(&self, columns: usize) -> Vec<Range<usize>> {
        let mut rows = Vec::new();
        let mut start = 0;
        for line in self.text.split('\n') {
            let clusters = line.graphemes(true);
            let cells: Vec<(&str, usize)> = clusters
                .map(|cluster| (cluster, width(&shown(cluster))))
                .collect();
            if cells.is_empty() {
                rows.push(start..start);
            }
            for row in break_between_words(&cells, columns) {
                let len: usize = cells[row].iter().map(|(cluster, _)| cluster.len()).sum();
                rows.push(start..start + len);
                start += len;
            }
            start += "\n".len();
        }
        rows
    }

    /// The rows, and the row and the column of the cursor. After a full row it is where
    /// the next one begins, because the next character goes there. If the line ends with
    /// the full row, an empty one follows for the cursor. A field of one line has no row
    /// below, so its cursor stays at the end.
    fn layout(&self, columns: usize) -> (Vec<Range<usize>>, (usize, usize)) {
        let mut rows = self.rows(columns);
        let cursor = self.cursor();
        let row = rows
            .iter()
            .rposition(|row| row.start <= cursor)
            .unwrap_or(0);
        let column = width(&shown(&self.text[rows[row].start..cursor]));
        if column < columns || self.kind == Kind::Line {
            return (rows, (row, column));
        }
        let end = rows[row].end;
        if rows.get(row + 1).is_none_or(|next| next.start > end) {
            rows.insert(row + 1, end..end);
        }
        (rows, (row + 1, 0))
    }

    /// How many rows [`Field::draw`] needs to show everything in an area of this width.
    pub(crate) fn height(&self, width: u16) -> usize {
        self.layout(columns_in(width)).0.len()
    }

    /// Draws the field into `area`, scrolled to the cursor, and returns where
    /// the cursor belongs. A field of one line that is too long for its row shows
    /// the part that the cursor is in.
    pub(crate) fn draw(
        &mut self,
        canvas: &mut Canvas<'_>,
        area: Rect,
        theme: &Theme,
    ) -> Option<(u16, u16)> {
        if area.is_empty() {
            return None;
        }
        let mut canvas = canvas.within(area);
        self.columns = columns_in(area.width);
        let (rows, (at, column)) = self.layout(self.columns);
        let visible = usize::from(area.height);
        self.first = self
            .first
            .min(rows.len().saturating_sub(visible))
            .clamp((at + 1).saturating_sub(visible), at);
        for (row, y) in rows.iter().skip(self.first).zip(area.y..area.bottom()) {
            canvas.put(
                area.x,
                y,
                &shown(&self.text[row.clone()]),
                theme.fg(Hue::Text),
            );
        }
        let x = u16::try_from(column)
            .unwrap_or(u16::MAX)
            .min(area.width - 1);
        let y = u16::try_from(at - self.first).unwrap_or(0);
        Some((area.x + x, area.y + y))
    }
}

/// How many columns of an area of this width have text. The last one is for the cursor
/// after a full row in a field of one line.
fn columns_in(width: u16) -> usize {
    usize::from(width.saturating_sub(1)).max(1)
}

/// How a part of the text is drawn. A character that changes the direction of
/// the text is made visible, as everywhere.
fn shown(text: &str) -> String {
    nook_client::text::lines(&text.replace('\t', TAB))
}

#[cfg(test)]
mod tests;
