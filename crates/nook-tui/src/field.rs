//! A field that the user types text in, in any language.
//!
//! The cursor and every edit go by grapheme cluster, which is what a person
//! takes for one character: a letter of Thai with its vowel signs or a family
//! emoji is one step, although it is several code points.

use std::ops::Range;

use nook_core::text::plain;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use unicode_segmentation::UnicodeSegmentation;

use crate::canvas::Canvas;
use crate::text::{break_between_words, width};
use crate::theme::{Hue, Theme};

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
mod tests {
    use std::process::Command;
    use std::time::Duration;

    use nook_test_support::{Terminal, TerminalOptions};
    use proptest::prelude::*;
    use ratatui::buffer::Buffer;
    use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
    use ratatui::layout::Rect;
    use ratatui::style::Style;
    use unicode_segmentation::UnicodeSegmentation;

    use super::{Field, Typed};
    use crate::canvas::Canvas;
    use crate::fixtures::{LANGUAGES, text};
    use crate::terminal::with_terminal;
    use crate::theme::{Depth, Scheme, Theme};

    const LONG: Duration = Duration::from_secs(60);

    fn lines(text: &str) -> Field {
        let mut field = Field::lines();
        field.insert(text);
        field
    }

    fn press(field: &mut Field, code: KeyCode, modifiers: KeyModifiers) {
        assert_eq!(field.key(KeyEvent::new(code, modifiers)), Typed::Editing);
    }

    fn plain(field: &mut Field, code: KeyCode) {
        press(field, code, KeyModifiers::NONE);
    }

    /// Draws the field, and returns the screen and where the cursor is.
    fn draw(field: &mut Field, width: u16, height: u16) -> (String, Option<(u16, u16)>) {
        let area = Rect::new(0, 0, width, height);
        let mut buffer = Buffer::empty(area);
        let cursor = field.draw(
            &mut Canvas::new(&mut buffer),
            area,
            &Theme::new(Scheme::Plain, Depth::Exact),
        );
        (text(&buffer), cursor)
    }

    /// What is before the cursor and after it, which typing a mark shows.
    fn around(field: &Field) -> (String, String) {
        let mut marked = field.clone();
        marked.insert("|");
        let (before, after) = marked.text().split_once('|').unwrap();
        (before.to_owned(), after.to_owned())
    }

    #[test]
    fn every_step_through_a_text_is_one_cluster() {
        for (language, text) in LANGUAGES {
            let clusters: Vec<&str> = text.graphemes(true).collect();
            let mut field = lines(text);
            for at in (0..clusters.len()).rev() {
                plain(&mut field, KeyCode::Left);
                let expected = (clusters[..at].concat(), clusters[at..].concat());
                assert_eq!(around(&field), expected, "{language}");
            }
            plain(&mut field, KeyCode::Left);
            for at in 1..=clusters.len() {
                plain(&mut field, KeyCode::Right);
                let expected = (clusters[..at].concat(), clusters[at..].concat());
                assert_eq!(around(&field), expected, "{language}");
            }
        }
    }

    #[test]
    fn every_deletion_is_one_cluster() {
        for (language, text) in LANGUAGES {
            let clusters: Vec<&str> = text.graphemes(true).collect();
            let mut backwards = lines(text);
            let mut forwards = lines(text);
            plain(&mut forwards, KeyCode::Home);
            for left in (0..clusters.len()).rev() {
                plain(&mut backwards, KeyCode::Backspace);
                assert_eq!(backwards.text(), clusters[..left].concat(), "{language}");
                plain(&mut forwards, KeyCode::Delete);
                let rest = clusters[clusters.len() - left..].concat();
                assert_eq!(forwards.text(), rest, "{language}");
            }
            plain(&mut backwards, KeyCode::Backspace);
            plain(&mut forwards, KeyCode::Delete);
            assert_eq!((backwards.text(), forwards.text()), ("", ""));
        }
    }

    #[test]
    fn a_word_is_what_unicode_takes_for_one_also_without_spaces() {
        for (text, left) in [
            ("fix the login", "fix the "),
            ("fix the login  ", "fix the "),
            ("검색 결과를", "검색 "),
            ("検索とカタカナ", "検索と"),
            ("並べ替え", "並べ替"),
            ("按时间", "按时"),
            ("ไว้ก่อน", "ไว้ก่อ"),
            ("खोज के परिणामों", "खोज के "),
            ("the 👨\u{200d}👩\u{200d}👧", "the "),
            ("word", ""),
            ("", ""),
        ] {
            for (code, modifiers) in [
                (KeyCode::Char('w'), KeyModifiers::CONTROL),
                (KeyCode::Backspace, KeyModifiers::ALT),
                (KeyCode::Backspace, KeyModifiers::CONTROL),
            ] {
                let mut field = lines(text);
                press(&mut field, code, modifiers);
                assert_eq!(field.text(), left, "{text:?}");
            }
            let mut field = lines(text);
            press(&mut field, KeyCode::Left, KeyModifiers::ALT);
            assert_eq!(around(&field).0, left, "{text:?}");
        }

        let mut field = lines("fix the login");
        plain(&mut field, KeyCode::Home);
        press(&mut field, KeyCode::Right, KeyModifiers::CONTROL);
        press(&mut field, KeyCode::Char('f'), KeyModifiers::ALT);
        assert_eq!(around(&field).0, "fix the");
        press(&mut field, KeyCode::Char('b'), KeyModifiers::ALT);
        assert_eq!(around(&field).0, "fix ");
    }

    #[test]
    fn an_edit_that_joins_clusters_puts_the_cursor_after_them() {
        // Two halves of a flag, with a letter between them.
        let mut field = lines("🇯x🇵");
        plain(&mut field, KeyCode::Left);
        plain(&mut field, KeyCode::Backspace);
        assert_eq!(around(&field), ("🇯🇵".to_owned(), String::new()));

        let mut field = lines("👨👩");
        plain(&mut field, KeyCode::Left);
        plain(&mut field, KeyCode::Char('\u{200d}'));
        assert_eq!(draw(&mut field, 10, 1).1, Some((2, 0)));
        plain(&mut field, KeyCode::Backspace);
        assert_eq!(field.text(), "👩", "what follows was not typed now");
    }

    #[test]
    fn text_that_comes_one_code_point_at_a_time_stays_together_anywhere_in_a_text() {
        let typed =
            LANGUAGES
                .iter()
                .map(|(_, text)| *text)
                .chain(["क्य", "🇫🇷", "❤\u{fe0f}\u{200d}🔥"]);
        for typed in typed {
            for existing in [
                "षा नमस्ते",
                "🇯🇵🇰🇷",
                "👍👩\u{200d}👧",
                "ที่นี่",
                "각각",
                "e\u{301}",
            ] {
                let clusters: Vec<&str> = existing.graphemes(true).collect();
                for at in 0..=clusters.len() {
                    let mut field = lines(existing);
                    plain(&mut field, KeyCode::Home);
                    for _ in 0..at {
                        plain(&mut field, KeyCode::Right);
                    }
                    for char in typed.chars() {
                        plain(&mut field, KeyCode::Char(char));
                    }
                    let expected = [&clusters[..at].concat(), typed, &clusters[at..].concat()];
                    assert_eq!(field.text(), expected.concat(), "{typed} at {at}");
                }
            }
        }
    }

    #[test]
    fn the_keys_of_a_line_stay_in_the_line() {
        let mut field = lines("one\ntwo three\nfour");
        plain(&mut field, KeyCode::Up);
        press(&mut field, KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert_eq!(around(&field).0, "one\n");
        press(&mut field, KeyCode::Char('e'), KeyModifiers::CONTROL);
        assert_eq!(around(&field).0, "one\ntwo three");
        press(&mut field, KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!(field.text(), "one\n\nfour");
    }

    #[test]
    fn up_and_down_go_by_the_rows_that_are_shown() {
        // Rows of 6 columns, and one for the cursor.
        let mut field = lines("検索結果を\nab");
        let (screen, cursor) = draw(&mut field, 7, 3);
        assert_eq!(screen, "検索結\n果を\nab");
        assert_eq!(cursor, Some((2, 2)));

        plain(&mut field, KeyCode::Up);
        assert_eq!(draw(&mut field, 7, 3).1, Some((2, 1)));
        plain(&mut field, KeyCode::End);
        plain(&mut field, KeyCode::Up);
        assert_eq!(draw(&mut field, 7, 3).1, Some((4, 0)));
        plain(&mut field, KeyCode::Up);
        assert_eq!(draw(&mut field, 7, 3).1, Some((4, 0)), "the top stops");
        plain(&mut field, KeyCode::Down);
        plain(&mut field, KeyCode::Down);
        assert_eq!(draw(&mut field, 7, 3).1, Some((2, 2)), "a shorter row");
        plain(&mut field, KeyCode::Down);
        assert_eq!(draw(&mut field, 7, 3).1, Some((2, 2)), "the end stops");
    }

    #[test]
    fn the_arrows_and_the_deletions_go_over_a_break_between_words() {
        let shown = "fix the\nlogin\nnow";
        let mut field = lines("fix the login now");
        // Rows of 8 columns.
        assert_eq!(draw(&mut field, 9, 3), (shown.to_owned(), Some((3, 2))));
        for expected in [(2, 2), (1, 2), (0, 2), (5, 1), (4, 1)] {
            plain(&mut field, KeyCode::Left);
            assert_eq!(draw(&mut field, 9, 3).1, Some(expected));
        }
        for expected in [(5, 1), (0, 2)] {
            plain(&mut field, KeyCode::Right);
            assert_eq!(draw(&mut field, 9, 3).1, Some(expected));
        }
        assert_eq!(around(&field).1, "now");
        assert_eq!(field.text(), "fix the login now", "it has no breaks");

        // Without the space, it is one word, which fills a row.
        let mut joined = field.clone();
        plain(&mut joined, KeyCode::Backspace);
        assert_eq!(joined.text(), "fix the loginnow");
        let expected = ("fix the\nloginnow\n".to_owned(), Some((5, 1)));
        assert_eq!(draw(&mut joined, 9, 3), expected);

        plain(&mut field, KeyCode::Left);
        plain(&mut field, KeyCode::Delete);
        assert_eq!(field, joined);
        plain(&mut field, KeyCode::Delete);
        assert_eq!(field.text(), "fix the loginow");
    }

    #[test]
    fn the_next_character_goes_into_the_cell_of_the_cursor() {
        // Rows of 4 columns. The cursor is at the mark.
        for (text, next, cell) in [
            ("abc|", 'x', (3, 0)),
            ("abcd|", 'x', (0, 1)),
            ("abcd|", '検', (0, 1)),
            ("検索|", '結', (0, 1)),
            ("abcdef|", 'x', (2, 1)),
            ("ab |", 'x', (3, 0)),
            ("abc |", 'x', (0, 1)),
            ("abcd |", 'x', (0, 1)),
            ("abcd  |", 'x', (0, 1)),
            ("a\t|", 'x', (0, 1)),
            // Before what is on the next row already, and before a space that hangs.
            ("abcd |ef", 'x', (0, 1)),
            ("abcd | ef", 'x', (0, 1)),
            ("abcd| ef", 'x', (0, 1)),
            ("検索|結果", '順', (0, 1)),
            // At the end of a full row, with another line below.
            ("abcd|\nef", 'x', (0, 1)),
            ("abcd |\nef", 'x', (0, 1)),
            ("ab\nabcd|", 'x', (0, 2)),
            ("\n|\nab", 'x', (0, 1)),
        ] {
            let (before, after) = text.split_once('|').unwrap();
            let mut field = lines(&[before, after].concat());
            for _ in after.graphemes(true) {
                plain(&mut field, KeyCode::Left);
            }
            assert_eq!(draw(&mut field, 5, 9).1, Some(cell), "{text:?}");

            plain(&mut field, KeyCode::Char(next));
            let (screen, _) = draw(&mut field, 5, 9);
            let row = screen.lines().nth(usize::from(cell.1)).unwrap();
            // No character before the cell is wide.
            let there = row.chars().nth(usize::from(cell.0));
            assert_eq!(there, Some(next), "{text:?}: {screen}");
        }
    }

    #[test]
    fn the_empty_row_after_a_full_one_is_there_only_for_the_cursor() {
        let mut field = lines("abcd\nef");
        assert_eq!(draw(&mut field, 5, 3).0, "abcd\nef\n");
        assert_eq!(field.height(5), 2);
        plain(&mut field, KeyCode::Home);
        plain(&mut field, KeyCode::Left);
        let expected = ("abcd\n\nef".to_owned(), Some((0, 1)));
        assert_eq!(draw(&mut field, 5, 3), expected);
        assert_eq!(field.height(5), 3);
        assert_eq!(field.height(6), 2);

        let mut up = field.clone();
        plain(&mut up, KeyCode::Up);
        let expected = ("abcd\nef\n".to_owned(), Some((0, 0)));
        assert_eq!(draw(&mut up, 5, 3), expected);
        plain(&mut field, KeyCode::Down);
        let expected = ("abcd\nef\n".to_owned(), Some((0, 1)));
        assert_eq!(draw(&mut field, 5, 3), expected);
        assert_eq!(around(&field).1, "ef");

        // The narrowest area has a column for the text.
        let mut field = lines("ab");
        assert_eq!(draw(&mut field, 1, 3), ("a\nb\n".to_owned(), Some((0, 2))));
        assert_eq!(field.height(0), 3);
    }

    #[test]
    fn up_and_down_go_over_a_break_between_words() {
        // Rows of 6 columns: `ab`, `cdefg`, and `h`.
        let mut field = lines("ab cdefg h");
        plain(&mut field, KeyCode::Left);
        plain(&mut field, KeyCode::Left);
        assert_eq!(draw(&mut field, 7, 3).1, Some((5, 1)));
        plain(&mut field, KeyCode::Up);
        // Behind the space, it would be in the row that it came from.
        assert_eq!(draw(&mut field, 7, 3).1, Some((2, 0)));
        plain(&mut field, KeyCode::Down);
        assert_eq!(draw(&mut field, 7, 3).1, Some((2, 1)));
        plain(&mut field, KeyCode::Down);
        assert_eq!(draw(&mut field, 7, 3).1, Some((1, 2)));

        // Between two spaces that hang, it is in the row below them.
        let mut field = lines("abcd  ef");
        for _ in 0..3 {
            plain(&mut field, KeyCode::Left);
        }
        assert_eq!(draw(&mut field, 5, 3).1, Some((0, 1)));
        plain(&mut field, KeyCode::Down);
        assert_eq!(draw(&mut field, 5, 3).1, Some((0, 1)));
        plain(&mut field, KeyCode::Up);
        assert_eq!(draw(&mut field, 5, 3).1, Some((0, 0)));
    }

    #[test]
    fn a_tab_that_does_not_fit_hangs_after_its_row() {
        let mut field = lines("abc\tde");
        // Rows of 5 columns, and then the 9 that it takes.
        assert_eq!(draw(&mut field, 6, 2), ("abc\nde".to_owned(), Some((2, 1))));
        assert_eq!(draw(&mut field, 10, 2).0, "abc    de\n");
    }

    #[test]
    fn a_text_that_is_higher_than_the_field_scrolls_with_the_cursor() {
        let mut field = lines("1\n2\n3\n4\n5");
        assert!(draw(&mut field, 40, 3).0.starts_with("3\n4\n5"));
        for _ in 0..3 {
            plain(&mut field, KeyCode::Up);
        }
        let (screen, cursor) = draw(&mut field, 40, 3);
        assert!(screen.starts_with("2\n3\n4"), "{screen}");
        assert_eq!(cursor, Some((1, 0)));
    }

    #[test]
    fn a_field_of_one_line_shows_the_part_with_the_cursor_and_counts_spaces() {
        let mut field = Field::line();
        field.insert("ab ");
        assert_eq!(draw(&mut field, 7, 1), ("ab".to_owned(), Some((3, 0))));

        field.insert("cdefgh");
        // It has no row below, so the last column is for the cursor.
        assert_eq!(draw(&mut field, 7, 1), ("cdefgh".to_owned(), Some((6, 0))));
        plain(&mut field, KeyCode::Char('i'));
        assert_eq!(draw(&mut field, 7, 1), ("i".to_owned(), Some((1, 0))));
        plain(&mut field, KeyCode::Home);
        assert_eq!(draw(&mut field, 7, 1), ("ab".to_owned(), Some((0, 0))));
    }

    #[test]
    fn characters_that_change_the_direction_are_kept_and_made_visible() {
        let mut field = lines("a\u{202e}b");
        assert_eq!(field.text(), "a\u{202e}b");
        let (screen, cursor) = draw(&mut field, 40, 2);
        assert!(screen.starts_with("a\\u{202e}b\n"), "{screen}");
        assert_eq!(cursor, Some((10, 0)));
    }

    #[test]
    fn a_shortcut_that_the_field_does_not_know_types_nothing() {
        let mut field = lines("");
        for modifiers in [
            KeyModifiers::CONTROL,
            KeyModifiers::ALT,
            KeyModifiers::SUPER,
        ] {
            press(&mut field, KeyCode::Char('x'), modifiers);
        }
        press(&mut field, KeyCode::Char('X'), KeyModifiers::SHIFT);
        assert_eq!(field.text(), "X");
    }

    /// Set in the environment of the child of the test below.
    const CHILD: &str = "NOOK_TUI_FIELD_CHILD";

    /// Shows a field on the terminal until it sends, and prints what it sent.
    #[test]
    fn child_sends_a_field() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        let sent = with_terminal(|terminal, keyboard| {
            let mut field = Field::lines();
            loop {
                terminal.draw(|frame| {
                    let mut area = frame.area();
                    area.height -= 1;
                    let theme = Theme::new(Scheme::Plain, Depth::Exact);
                    let mut canvas = Canvas::new(frame.buffer_mut());
                    canvas.put(0, area.height, keyboard.new_line(), Style::new());
                    let cursor = field.draw(&mut canvas, area, &theme);
                    frame.set_cursor_position(cursor.unwrap());
                })?;
                match event::read()? {
                    Event::Key(key) => {
                        if field.key(key) == Typed::Send {
                            return Ok(field.text().to_owned());
                        }
                    }
                    Event::Paste(text) => field.insert(&text),
                    _ => {}
                }
            }
        });
        println!("sent {:?}", sent.unwrap());
    }

    #[test]
    fn the_keys_for_a_new_line_and_pasted_line_breaks_do_not_send_and_enter_does() {
        for (exact_keys, hint, keys) in [
            (false, "ctrl+j", &["\x1b\r", "\n"][..]),
            (
                true,
                "shift+enter",
                &["\x1b[13;2u", "\x1b[13;3u", "\x1b[106;5u"],
            ),
        ] {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args(["--exact", "field::tests::child_sends_a_field"])
                .args(["--nocapture", "--test-threads=1"])
                .env(CHILD, "1");
            let options = TerminalOptions::default()
                .size(24, 200)
                .exact_keys(exact_keys);
            let mut terminal = Terminal::spawn(command, &options);
            terminal.wait_for_text(LONG, hint);

            let mut expected = String::new();
            for (key, number) in keys.iter().zip(1..) {
                terminal.send(format!("{number}検{key}").as_bytes());
                expected.extend([number.to_string().as_str(), "検\n"]);
            }
            terminal
                .send("\x1b[200~\x1b[31mpa\x1b]0;title\x07sted\x1b[0m\rend\r\x1b[201~".as_bytes());
            expected.push_str("pasted\nend\n");
            terminal.send(b"last");
            expected.push_str("last");
            // The field is still open, with every line on a row of its own.
            terminal.wait_for(LONG, |screen| {
                let rows: Vec<String> = screen.rows(0, 200).collect();
                let shown: Vec<&str> = expected.lines().collect();
                (screen.alternate_screen()
                    && rows
                        .iter()
                        .zip(&shown)
                        .all(|(row, line)| row.trim_end() == *line))
                .then_some(())
            });

            terminal.send(b"\r");
            terminal.wait_for_exit(LONG);
            let screen = terminal.screen_text();
            assert!(screen.contains(&format!("sent {expected:?}")), "{screen}");
        }
    }

    /// Keys that edit, and text that joins and splits clusters.
    fn edits() -> impl Strategy<Value = Vec<(KeyCode, KeyModifiers, String)>> {
        let code = prop_oneof![
            Just(KeyCode::Left),
            Just(KeyCode::Right),
            Just(KeyCode::Up),
            Just(KeyCode::Down),
            Just(KeyCode::Home),
            Just(KeyCode::End),
            Just(KeyCode::Backspace),
            Just(KeyCode::Delete),
            prop::sample::select(vec!['j', 'w', 'u', 'a', 'e', 'b', 'f', 'h'])
                .prop_map(KeyCode::Char),
            any::<char>().prop_map(KeyCode::Char),
        ];
        let modifiers = prop::sample::select(vec![
            KeyModifiers::NONE,
            KeyModifiers::CONTROL,
            KeyModifiers::ALT,
        ]);
        let pieces = [
            "\u{200d}",
            "👨",
            "👩",
            "🏽",
            "🇯",
            "🇵",
            "\u{301}",
            "\u{fe0f}",
            "e",
            " ",
            "\r",
            "\n",
            "\t",
            "ที่",
            "\u{e33}",
            "न",
            "\u{94d}",
            "द",
            "ी",
            "\u{1112}",
            "\u{1161}",
            "\u{11ab}",
            "検",
            "カ",
            "\u{3099}",
            "\u{1b}",
            "[",
            "\u{202e}",
            "ب",
        ];
        let pasted = prop_oneof![
            3 => prop::collection::vec(prop::sample::select(pieces.to_vec()), 0..6)
                .prop_map(|pieces| pieces.concat()),
            1 => any::<String>(),
        ];
        prop::collection::vec((code, modifiers, pasted), 0..40)
    }

    proptest! {
        #[test]
        fn the_cursor_is_always_between_clusters_whatever_is_typed(
            edits in edits(),
            one_line in any::<bool>(),
            width in 1_u16..20,
        ) {
            let mut field = if one_line {
                Field::line()
            } else {
                Field::lines()
            };
            for (code, modifiers, pasted) in edits {
                for paste in [false, true] {
                    if paste {
                        field.insert(&pasted);
                    } else {
                        field.key(KeyEvent::new(code, modifiers));
                    }
                    let cursor = field.cursor();
                    let mut boundaries = field.text.grapheme_indices(true).map(|(index, _)| index);
                    prop_assert!(
                        cursor == field.text.len() || boundaries.any(|at| at == cursor),
                        "{:?} at {}", field.text, cursor
                    );
                    let controls = field.text.chars().any(|char| {
                        char.is_control() && (one_line || !matches!(char, '\n' | '\t'))
                    });
                    prop_assert!(!controls, "{:?}", field.text);
                    let (_, cursor) = draw(&mut field, width, 3);
                    let (x, y) = cursor.unwrap();
                    prop_assert!(x < width && y < 3);
                }
            }
        }
    }
}
