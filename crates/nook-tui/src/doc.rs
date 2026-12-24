//! Long text that is read in part: a log, a patch, or a prompt.
//!
//! The text is kept as the bytes that were read, with the place where each line
//! begins. Only the lines that are drawn are turned into text, escaped, and
//! wrapped, so a drawing costs the same for ten lines and for 100,000. A line
//! that is very long is kept as several ones, so that it costs no more either.

use std::cell::Cell;
use std::ops::Range;

use nook_client::text::{lines, one_line};
use nook_core::task_log::reports_failure;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;

use crate::details::operations::REFUSED;
use crate::text::{fit, fit_row, fold, word_rows, wrap};

/// The most bytes of one line. What follows is shown as another line.
const MAX_LINE: usize = 4096;

/// What a tab is drawn as.
const TAB: &str = "    ";

/// How the lines of a [`Doc`] are to be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Plain,
    Log,
    /// The output of [`patch`](crate::patch::readable).
    Patch,
    /// The rows that [`rows`](crate::details::operations::rows) gives.
    Operations,
    /// Lines that were given with their kinds, as in [`Doc::add`].
    Styled,
}

/// Where the rows of a line may end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Breaks {
    /// At any column, for a log or a patch, where each column counts.
    Anywhere,
    /// Between words, for what a person or an agent wrote in sentences.
    BetweenWords,
    /// Nowhere. A line is one row, and what does not fit is cut off.
    Never,
}

/// What a line of a patch or a log is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineKind {
    Plain,
    Added,
    Removed,
    Hunk,
    File,
    /// It reports that something went wrong.
    Failure,
    /// It says what waits for the user.
    Waits,
    /// Nook wrote it, and it names the issue of the task.
    Issue,
    /// It names a person.
    Author,
    /// It matters less.
    Quiet,
}

/// Bytes with an index of their lines.
#[derive(Debug, Clone)]
pub(crate) struct Doc {
    kind: Kind,
    breaks: Breaks,
    bytes: Vec<u8>,
    /// Where each line begins. The last one may be empty and not begun yet.
    starts: Vec<usize>,
    /// How many bytes were turned into text so far. A test checks with it that a
    /// drawing does not read more than it shows.
    formatted: Cell<usize>,
    /// Where each line that was given with its kind begins, for [`Kind::Styled`].
    styles: Vec<(usize, LineKind)>,
}

impl Doc {
    pub(crate) fn new(kind: Kind) -> Self {
        Self {
            kind,
            breaks: Breaks::Anywhere,
            bytes: Vec::new(),
            starts: vec![0],
            formatted: Cell::new(0),
            styles: Vec::new(),
        }
    }

    /// A text of these lines, each of its own kind.
    pub(crate) fn styled<'a>(lines: impl IntoIterator<Item = (LineKind, &'a str)>) -> Self {
        let mut doc = Self::new(Kind::Styled);
        for (kind, text) in lines {
            doc.add(kind, text);
        }
        doc
    }

    /// The same for sentences, which are broken between words.
    pub(crate) fn written(lines: &[(LineKind, String)]) -> Self {
        let lines = lines.iter().map(|(kind, text)| (*kind, text.as_str()));
        Self::styled(lines).broken(Breaks::BetweenWords)
    }

    /// The same text, with its rows broken as `breaks` says.
    pub(crate) fn broken(self, breaks: Breaks) -> Self {
        Self { breaks, ..self }
    }

    /// Adds one line to a text of [`Kind::Styled`]. A line break in it is a space.
    pub(crate) fn add(&mut self, kind: LineKind, text: &str) {
        self.styles.push((self.bytes.len(), kind));
        self.push(text.replace('\n', " ").as_bytes());
        self.push(b"\n");
    }

    /// Adds what comes after the bytes it has.
    pub(crate) fn push(&mut self, more: &[u8]) {
        let mut from = self.bytes.len();
        self.bytes.extend_from_slice(more);
        loop {
            let start = self.starts[self.starts.len() - 1];
            let limit = start + MAX_LINE;
            let end = limit.min(self.bytes.len());
            let newline = self.bytes[from..end].iter().position(|&byte| byte == b'\n');
            from = match newline {
                Some(at) => from + at + 1,
                None if self.bytes.len() > limit => {
                    // Not inside a character, which has at most four bytes.
                    let inside = |at: usize| self.bytes[at] & 0xc0 == 0x80;
                    (limit - 3..=limit)
                        .rev()
                        .find(|&at| !inside(at))
                        .unwrap_or(limit)
                }
                None => return,
            };
            self.starts.push(from);
        }
    }

    /// How many lines there are.
    pub(crate) fn len(&self) -> usize {
        let last = self.starts[self.starts.len() - 1];
        self.starts.len() - usize::from(last == self.bytes.len())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    fn line(&self, line: usize) -> &[u8] {
        let end = self.starts.get(line + 1).map_or(self.bytes.len(), |&at| at);
        &self.bytes[self.starts[line]..end]
    }

    /// Whether a line has `needle`, which is folded, in it as it is drawn.
    fn has(&self, line: usize, needle: &str) -> bool {
        let bytes = self.line(line).trim_ascii_end();
        // Most lines need no folding, and there can be a lot of them.
        if bytes.iter().all(|byte| matches!(byte, b' '..=b'~')) {
            let mut parts = bytes.windows(needle.len().max(1));
            return parts.any(|part| part.eq_ignore_ascii_case(needle.as_bytes()));
        }
        let text = String::from_utf8_lossy(bytes).replace('\t', TAB);
        fold(&one_line(&text)).contains(needle)
    }

    /// The line that shows line `number` of the new file, from 1, in a patch of one
    /// file.
    fn line_of(&self, number: u32) -> Option<usize> {
        let mut next = None;
        for line in 0..self.len() {
            let bytes = self.line(line);
            if bytes.starts_with(b"@@") {
                next = new_start(bytes);
            } else if next == Some(number) && !bytes.starts_with(b"-") {
                return Some(line);
            } else if matches!(bytes.first(), Some(b' ' | b'+')) {
                next = next.map(|next| next + 1);
            }
        }
        None
    }

    /// The rows of a line, at least one, each at most `columns` wide but for the spaces
    /// that hang after a row that is broken between words.
    fn rows(&self, line: usize, columns: usize) -> Vec<String> {
        let bytes = self.line(line);
        self.formatted.set(self.formatted.get() + bytes.len());
        let text = String::from_utf8_lossy(bytes).replace('\t', TAB);
        let mut rows = match self.breaks {
            Breaks::Anywhere => wrap(&text, columns, usize::MAX),
            Breaks::BetweenWords => word_rows(&text, columns),
            Breaks::Never => vec![fit(text.trim_end(), columns)],
        };
        if rows.is_empty() {
            rows.push(String::new());
        }
        rows
    }

    /// The graphemes of a line as they are drawn, for copying them. A tab is in the first
    /// of the spaces that it is drawn as, and the others are empty. Blanks at the end are
    /// not drawn, but belong to the text.
    pub(crate) fn cells(&self, line: usize) -> Vec<String> {
        let text = String::from_utf8_lossy(self.line(line));
        let text = text.trim_end_matches(['\r', '\n']);
        let mut tabs = Vec::new();
        let mut end = 0;
        for part in text.split('\t') {
            end += lines(part).len();
            tabs.push(end..end + TAB.len());
            end += TAB.len();
        }
        // Nothing follows the last part.
        tabs.pop();
        let shown = lines(&text.replace('\t', TAB));
        let cells = shown.grapheme_indices(true).map(|(at, grapheme)| {
            let next = tabs.partition_point(|tab| tab.end <= at);
            match tabs.get(next) {
                Some(tab) if tab.start == at => "\t",
                Some(tab) if tab.contains(&at) && grapheme == " " => "",
                _ => grapheme,
            }
            .to_owned()
        });
        cells.collect()
    }

    /// Whether the next line only goes on with this one, which is very long.
    pub(crate) fn goes_on(&self, line: usize) -> bool {
        let next = self.starts.get(line + 1);
        next.is_some_and(|&next| next < self.bytes.len() && self.bytes[next - 1] != b'\n')
    }

    /// What a line is. The rest of a very long line is what its beginning is.
    pub(crate) fn line_kind(&self, mut line: usize) -> LineKind {
        if self.kind == Kind::Plain {
            return LineKind::Plain;
        }
        if self.kind == Kind::Styled {
            // A line that was split is of the kind of the whole.
            let start = self.starts[line];
            let next = self.styles.partition_point(|&(from, _)| from <= start);
            return self.styles[next - 1].1;
        }
        while line > 0 && self.bytes[self.starts[line] - 1] != b'\n' {
            line -= 1;
        }
        let text = &self.bytes[self.starts[line]..];
        if self.kind == Kind::Log {
            return if reports_failure(self.line(line)) {
                LineKind::Failure
            } else {
                LineKind::Plain
            };
        }
        if self.kind == Kind::Operations {
            return if text.starts_with(REFUSED.as_bytes()) {
                LineKind::Failure
            } else {
                LineKind::Plain
            };
        }
        match text.first() {
            Some(b'+') => LineKind::Added,
            Some(b'-') => LineKind::Removed,
            Some(b'@') => LineKind::Hunk,
            _ if text.starts_with(crate::patch::FILE.as_bytes()) => LineKind::File,
            _ => LineKind::Plain,
        }
    }

    #[cfg(test)]
    pub(crate) fn take_formatted(&self) -> usize {
        self.formatted.take()
    }
}

/// The line of the new file that a hunk begins with: 18 in `@@ -1,9 +18,9 @@`.
fn new_start(header: &[u8]) -> Option<u32> {
    let header = std::str::from_utf8(header.get(..header.len().min(64))?).ok()?;
    let new = header.split(' ').find_map(|part| part.strip_prefix('+'))?;
    new.split(',').next()?.parse().ok()
}

/// The places of the graphemes in `rows`, which are one line, that are part of
/// `needle`. A match can go over the end of a row.
fn found_in(rows: &[String], needle: &str) -> Vec<Vec<Range<usize>>> {
    // Where each grapheme is, and where its folded form begins in the whole.
    let mut places = Vec::new();
    let mut whole = String::new();
    for (row, text) in rows.iter().enumerate() {
        for (at, grapheme) in text.graphemes(true).enumerate() {
            places.push((whole.len(), row, at));
            whole.push_str(&fold(grapheme));
        }
    }
    let mut found = vec![Vec::new(); rows.len()];
    for (start, part) in whole.match_indices(needle) {
        let end = start + part.len();
        let first = places.partition_point(|&(from, ..)| from <= start) - 1;
        for &(from, row, at) in &places[first..] {
            if from >= end {
                break;
            }
            let ranges: &mut Vec<Range<usize>> = &mut found[row];
            match ranges.last_mut() {
                Some(range) if range.end >= at => range.end = at + 1,
                _ => ranges.push(at..at + 1),
            }
        }
    }
    found
}

/// A row of a wrapped line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    line: usize,
    row: usize,
}

/// What is at the top of the area that shows a [`Doc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Top {
    At(Place),
    /// So far down that the end is in view, also when more text comes.
    End,
}

/// A row to draw.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) line: usize,
    /// How many graphemes of the line are in the rows before.
    pub(crate) from: usize,
    pub(crate) text: String,
    /// The graphemes that were looked for, by their places.
    pub(crate) found: Vec<Range<usize>>,
}

/// A [`Doc`] and the part of it that is in view.
#[derive(Debug, Clone)]
pub(crate) struct Pager {
    pub(crate) doc: Doc,
    top: Top,
    /// The columns and rows of the area it was drawn in the last time.
    size: (usize, usize),
    /// The first and the last line that were drawn the last time.
    shown: (usize, usize),
    /// The line that was found last.
    found: Option<usize>,
    /// The line that the text is shown for.
    about: Option<usize>,
    /// The line that has to be in view in the next drawing.
    wanted: Option<usize>,
}

impl Pager {
    /// Shows `doc` from its beginning, or from its end.
    pub(crate) fn new(doc: Doc, at_the_end: bool) -> Self {
        let mut pager = Self {
            doc,
            top: Top::End,
            size: (1, 1),
            shown: (0, 0),
            found: None,
            about: None,
            wanted: None,
        };
        if !at_the_end {
            pager.go_to_start();
        }
        pager
    }

    /// Shows `doc` in place of the one it has, where the user was.
    pub(crate) fn replace(&mut self, doc: Doc) {
        self.doc = doc;
        (self.found, self.about, self.wanted) = (None, None, None);
        self.shown = (0, 0);
    }

    /// Shows `doc` in place of the one it has. What was the line at the top is now the
    /// line that `moved` gives for it.
    pub(crate) fn replace_and_move(&mut self, doc: Doc, moved: impl FnOnce(usize) -> usize) {
        let Place { line, row } = self.place();
        self.replace(doc);
        let line = moved(line);
        // The line can have become shorter.
        let last = match self.doc.len() {
            len if line < len => self.doc.rows(line, self.size.0).len() - 1,
            _ => 0,
        };
        let row = row.min(last);
        self.top = Top::At(Place { line, row });
    }

    pub(crate) fn go_to_start(&mut self) {
        self.top = Top::At(Place { line: 0, row: 0 });
    }

    pub(crate) fn go_to_end(&mut self) {
        self.top = Top::End;
    }

    /// Shows the line of a patch that has line `number` of the new file, and points
    /// at it.
    pub(crate) fn lead_to(&mut self, number: u32) {
        self.about = self.doc.line_of(number);
        self.wanted = self.about;
    }

    /// Whether the user is led to this line.
    pub(crate) fn points_at(&self, line: usize) -> bool {
        self.found.or(self.about) == Some(line)
    }

    /// The place from which `line` is in view with some lines above it.
    fn above(&self, mut line: usize) -> Place {
        let (columns, rows) = self.size;
        let mut room = rows / 3;
        while line > 0 {
            let height = self.doc.rows(line - 1, columns).len();
            if height > room {
                break;
            }
            (line, room) = (line - 1, room - height);
        }
        Place { line, row: 0 }
    }

    pub(crate) fn forget_found(&mut self) {
        self.found = None;
    }

    /// Goes to the next or the previous line that has `needle`, which is folded, in
    /// it, and round. It begins at the line that was found last, or at the top if
    /// that is not in view. Returns whether there is one.
    pub(crate) fn find(&mut self, needle: &str, forward: bool) -> bool {
        let (first, last) = self.shown;
        let count = self.doc.len();
        let from = self.found.filter(|line| (first..=last).contains(line));
        let mut lines = (0..count).map(|offset| match (from, forward) {
            (Some(from), true) => (from + 1 + offset) % count,
            (None, true) => (first + offset) % count,
            (from, false) => (from.unwrap_or(first) + 2 * count - 1 - offset) % count,
        });
        let Some(line) = lines.find(|&line| self.doc.has(line, needle)) else {
            return false;
        };
        self.found = Some(line);
        if !(first..=last).contains(&line) {
            self.wanted = Some(line);
            self.shown = (line, line);
        }
        true
    }

    /// The rows that an area of `columns` and `rows` shows, with the places of
    /// `needle`, which is folded.
    pub(crate) fn view(&mut self, columns: usize, rows: usize, needle: Option<&str>) -> Vec<Row> {
        self.size = (columns, rows);
        if let Some(line) = self.wanted.take() {
            self.top = Top::At(self.above(line));
        }
        let top = self.place();
        let mut shown = Vec::new();
        for line in top.line..self.doc.len() {
            let skip = if line == top.line { top.row } else { 0 };
            let wrapped = self.doc.rows(line, columns);
            let mut found = needle.map_or(Vec::new(), |needle| found_in(&wrapped, needle));
            found.resize(wrapped.len(), Vec::new());
            let mut next = 0;
            let all = wrapped.into_iter().zip(found).map(|(text, found)| {
                let from = next;
                next += text.graphemes(true).count();
                Row {
                    line,
                    from,
                    text: fit_row(&text, columns),
                    found,
                }
            });
            shown.extend(all.skip(skip).take(rows - shown.len()));
            if shown.len() == rows {
                break;
            }
        }
        if let (Some(first), Some(last)) = (shown.first(), shown.last()) {
            self.shown = (first.line, last.line);
        }
        shown
    }

    /// The first place from which the end is in view.
    fn last_place(&self) -> Place {
        let (columns, rows) = self.size;
        let mut left = rows;
        for line in (0..self.doc.len()).rev() {
            let height = self.doc.rows(line, columns).len();
            if height >= left {
                let row = height - left;
                return Place { line, row };
            }
            left -= height;
        }
        Place { line: 0, row: 0 }
    }

    fn place(&self) -> Place {
        let last = self.last_place();
        match self.top {
            Top::End => last,
            Top::At(place) => place.min(last),
        }
    }

    /// Whether the end of the text was in view in the last drawing.
    pub(crate) fn shows_its_end(&self) -> bool {
        self.place() == self.last_place()
    }

    /// Moves by `by` rows. Moving to the end stays there when more text comes.
    pub(crate) fn scroll(&mut self, by: isize) {
        let (columns, last) = (self.size.0, self.last_place());
        let mut place = self.place();
        for _ in 0..by.unsigned_abs() {
            if by > 0 {
                if place >= last {
                    break;
                }
                place.row += 1;
                if place.row >= self.doc.rows(place.line, columns).len() {
                    place = Place {
                        line: place.line + 1,
                        row: 0,
                    };
                }
            } else if place.row > 0 {
                place.row -= 1;
            } else if place.line > 0 {
                let line = place.line - 1;
                let row = self.doc.rows(line, columns).len() - 1;
                place = Place { line, row };
            } else {
                break;
            }
        }
        self.top = if place >= last {
            Top::End
        } else {
            Top::At(place)
        };
    }

    /// Moves by half of the area, at least one row.
    pub(crate) fn half_page(&mut self, down: bool) {
        let half = isize::try_from(self.size.1 / 2).unwrap_or(1).max(1);
        self.scroll(if down { half } else { -half });
    }

    /// Does what `key` does to the text of a dialog, which is not shown beside another part.
    pub(crate) fn key(&mut self, key: KeyEvent) {
        let is_control = key.modifiers == KeyModifiers::CONTROL;
        match key.code {
            KeyCode::Char('d') if is_control => self.half_page(true),
            KeyCode::Char('u') if is_control => self.half_page(false),
            _ if is_control => {}
            KeyCode::Char('j') | KeyCode::Down => self.scroll(1),
            KeyCode::Char('k') | KeyCode::Up => self.scroll(-1),
            KeyCode::Char('g') | KeyCode::Home => self.go_to_start(),
            KeyCode::Char('G') | KeyCode::End => self.go_to_end(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use unicode_segmentation::UnicodeSegmentation;

    use super::{Breaks, Doc, Kind, LineKind, MAX_LINE, Pager};
    use crate::text::fold;

    fn doc(bytes: &[u8]) -> Doc {
        let mut doc = Doc::new(Kind::Plain);
        doc.push(bytes);
        doc
    }

    fn view(pager: &mut Pager, columns: usize, rows: usize) -> Vec<String> {
        let rows = pager.view(columns, rows, None).into_iter();
        rows.map(|row| row.text).collect()
    }

    #[test]
    fn bytes_in_pieces_have_the_same_lines_as_all_at_once() {
        let mut bytes = "a\n\n検索結果\nb\r\n\t\u{1b}[2Jc\n".as_bytes().to_vec();
        bytes.extend_from_slice(b"\xff\xfe no newline \xe5");
        let all = view(&mut Pager::new(doc(&bytes), false), 40, 20);
        assert_eq!(
            all,
            [
                "a",
                "",
                "検索結果",
                "b",
                "    \\u{1b}[2Jc",
                "\u{fffd}\u{fffd} no newline \u{fffd}",
            ]
        );

        for size in 1..=bytes.len() {
            let mut pieces = Doc::new(Kind::Plain);
            for piece in bytes.chunks(size) {
                pieces.push(piece);
            }
            assert_eq!(pieces.len(), 6, "pieces of {size}");
            let shown = view(&mut Pager::new(pieces, false), 40, 20);
            assert_eq!(shown, all, "pieces of {size}");
        }
    }

    #[test]
    fn a_very_long_line_is_shown_whole_and_costs_no_more_than_the_part_in_view() {
        let long = "検".repeat(1_000_000);
        let mut pager = Pager::new(doc(long.as_bytes()), false);

        let top = view(&mut pager, 20, 4);
        assert!(pager.doc.take_formatted() < 10 * MAX_LINE);
        assert_eq!(top, vec!["検".repeat(10); 4]);

        pager.go_to_end();
        let end = view(&mut pager, 20, 4);
        assert!(pager.doc.take_formatted() < 10 * MAX_LINE);
        assert!(!end.concat().contains('\u{fffd}'), "{end:?}");

        // Nothing is lost where the line is split.
        let split = doc("検".repeat(MAX_LINE).as_bytes());
        let mut count = 0;
        for line in 0..split.len() {
            count += split.rows(line, 20).concat().chars().count();
        }
        assert_eq!(count, MAX_LINE);
    }

    #[test]
    fn scrolling_goes_row_by_row_and_stops_at_both_ends() {
        let mut pager = Pager::new(doc(b"1\nabcdef\n3\n4\n5\n"), false);
        assert_eq!(view(&mut pager, 3, 3), ["1", "abc", "def"]);

        pager.scroll(2);
        assert_eq!(view(&mut pager, 3, 3), ["def", "3", "4"]);
        pager.scroll(100);
        assert_eq!(view(&mut pager, 3, 3), ["3", "4", "5"]);
        pager.scroll(-1);
        assert_eq!(view(&mut pager, 3, 3), ["def", "3", "4"]);
        pager.scroll(-100);
        assert_eq!(view(&mut pager, 3, 3), ["1", "abc", "def"]);
        pager.half_page(true);
        assert_eq!(view(&mut pager, 3, 3), ["abc", "def", "3"]);
    }

    #[test]
    fn the_keys_of_a_dialog_scroll_its_text() {
        let control = |char| KeyEvent::new(KeyCode::Char(char), KeyModifiers::CONTROL);
        let plain = |char| KeyEvent::from(KeyCode::Char(char));
        let mut pager = Pager::new(doc(b"1\n2\n3\n4\n5\n6\n7\n8\n9\n"), false);
        assert_eq!(view(&mut pager, 3, 4)[0], "1");
        for (key, first) in [
            (plain('j'), "2"),
            (KeyCode::Down.into(), "3"),
            (plain('k'), "2"),
            (KeyCode::Up.into(), "1"),
            (control('d'), "3"),
            // Without ctrl, these two are no keys of the text, and with it, the others are none.
            (plain('d'), "3"),
            (plain('u'), "3"),
            (control('j'), "3"),
            (control('G'), "3"),
            (control('u'), "1"),
            (plain('G'), "6"),
            (plain('g'), "1"),
            (KeyCode::End.into(), "6"),
            (KeyCode::Home.into(), "1"),
        ] {
            pager.key(key);
            assert_eq!(view(&mut pager, 3, 4)[0], first, "{key:?}");
        }
    }

    #[test]
    fn the_end_stays_in_view_when_text_comes_unless_the_user_went_up() {
        let mut pager = Pager::new(doc(b"1\n2\n3\n"), true);
        assert_eq!(view(&mut pager, 5, 2), ["2", "3"]);
        pager.doc.push(b"4\n");
        assert_eq!(view(&mut pager, 5, 2), ["3", "4"]);

        pager.scroll(-1);
        pager.doc.push(b"5\n");
        assert_eq!(view(&mut pager, 5, 2), ["2", "3"]);

        pager.scroll(10);
        pager.doc.push(b"6\n");
        assert_eq!(view(&mut pager, 5, 2), ["5", "6"]);
    }

    #[test]
    fn an_empty_text_and_an_area_without_room_show_nothing() {
        assert_eq!(view(&mut Pager::new(doc(b""), true), 5, 2), [""; 0]);
        assert_eq!(doc(b"").len(), 0);
        let mut pager = Pager::new(doc("検\n".as_bytes()), true);
        for (columns, rows) in [(0, 0), (0, 3), (3, 0), (1, 1)] {
            view(&mut pager, columns, rows);
            pager.scroll(1);
            pager.scroll(-1);
        }
    }

    #[test]
    fn the_rest_of_a_long_line_is_of_the_same_kind_as_its_beginning() {
        use LineKind::{Added, Hunk, Plain, Removed};
        let mut patch = Doc::new(Kind::Patch);
        patch.push(format!("@@ -1 +1 @@\n+{}\n-x\n y\n", "-".repeat(3 * MAX_LINE)).as_bytes());

        let kinds: Vec<_> = (0..patch.len()).map(|line| patch.line_kind(line)).collect();

        assert_eq!(kinds, [Hunk, Added, Added, Added, Added, Removed, Plain]);
    }

    #[test]
    fn a_search_goes_round_in_both_directions_and_takes_the_forms_of_a_word_for_the_same() {
        let text = "one\ntwo ガード\nthree\nTWO ｶﾞｰﾄﾞ\nfive\n";
        let mut pager = Pager::new(doc(text.as_bytes()), false);
        let mut go = |needle: &str, forward| {
            view(&mut pager, 20, 2);
            let found = pager.find(&fold(needle), forward);
            view(&mut pager, 20, 2);
            let at: Vec<usize> = (0..5).filter(|&line| pager.points_at(line)).collect();
            (found, at)
        };

        assert_eq!(go("ガード", true), (true, vec![1]));
        assert_eq!(go("ガード", true), (true, vec![3]));
        assert_eq!(go("ガード", true), (true, vec![1]), "round");
        assert_eq!(go("two", false), (true, vec![3]), "back, round");
        assert_eq!(go("two", false), (true, vec![1]));
        assert_eq!(go("six", true), (false, vec![1]), "nothing moves");
    }

    #[test]
    fn a_search_begins_at_what_is_in_view_and_brings_the_line_into_view() {
        let lines = (0..100).map(|line| format!("line {line}\n"));
        let lines = lines.collect::<Vec<_>>().concat();
        let mut pager = Pager::new(doc(lines.as_bytes()), false);
        view(&mut pager, 20, 9);
        pager.scroll(50);
        view(&mut pager, 20, 9);

        assert!(pager.find("line 1", true));
        let shown = view(&mut pager, 20, 9);
        assert_eq!(shown[0], "line 0", "there is none after line 50");

        assert!(pager.find("line 70", true));
        assert_eq!(view(&mut pager, 20, 9)[3], "line 70", "with lines above it");

        let mut empty = Pager::new(doc(b""), false);
        assert!(!empty.find("a", true));
        assert!(!empty.find("a", false));
    }

    fn prose(text: &str) -> Pager {
        Pager::new(doc(text.as_bytes()).broken(Breaks::BetweenWords), false)
    }

    #[test]
    fn a_text_in_sentences_is_broken_between_words_and_a_log_at_the_last_column() {
        let text = "alpha beta gamma\n";
        assert_eq!(view(&mut prose(text), 10, 5), ["alpha beta", "gamma"]);
        assert_eq!(view(&mut prose(text), 11, 5), ["alpha beta ", "gamma"]);
        assert_eq!(view(&mut prose(text), 16, 5), ["alpha beta gamma"]);
        let log = &mut Pager::new(doc(text.as_bytes()), false);
        assert_eq!(view(log, 10, 5), ["alpha beta", " gamma"]);
        // The space at the end of a row is not drawn, but it is in the line.
        let rows = prose(text).view(10, 5, None);
        let froms: Vec<usize> = rows.iter().map(|row| row.from).collect();
        assert_eq!(froms, [0, 11]);
        let rows = prose(text).view(5, 5, None);
        let froms: Vec<usize> = rows.iter().map(|row| row.from).collect();
        assert_eq!(froms, [0, 6, 11]);
    }

    #[test]
    fn scrolling_and_another_width_go_by_the_rows_between_words() {
        let mut pager = prose("one two three\nfour\n");
        assert_eq!(view(&mut pager, 7, 2), ["one two", "three"]);
        pager.scroll(1);
        assert_eq!(view(&mut pager, 7, 2), ["three", "four"]);
        pager.scroll(-1);
        pager.half_page(true);
        assert_eq!(view(&mut pager, 7, 2), ["three", "four"]);
        // In fewer columns the same text has more rows, each a word.
        pager.go_to_start();
        assert_eq!(view(&mut pager, 5, 4), ["one ", "two ", "three", "four"]);
        pager.scroll(2);
        assert_eq!(view(&mut pager, 5, 2), ["three", "four"]);
        pager.go_to_end();
        assert_eq!(view(&mut pager, 13, 2), ["one two three", "four"]);
        assert_eq!(view(&mut pager, 4, 3), ["thre", "e", "four"]);
    }

    #[test]
    fn what_was_found_over_a_break_between_words_is_marked_in_both_rows() {
        let mut pager = prose("alpha beta gamma\nbeta\n");
        let needle = fold("BETA GAMMA");
        assert!(pager.find(&needle, true));
        let rows = pager.view(10, 5, Some(&needle));
        let found: Vec<Vec<(usize, usize)>> = { rows.iter() }
            .map(|row| row.found.iter().map(|at| (at.start, at.end)).collect())
            .collect();
        // The space that hangs after the first row is the eleventh grapheme.
        assert_eq!(found, [vec![(6, 11)], vec![(0, 5)], vec![]]);
        assert!(pager.points_at(0));
        assert!(!pager.find(&fold("beta  gamma"), true));
    }

    #[test]
    fn what_was_found_is_marked_also_where_a_row_ends_inside_it() {
        let mut pager = Pager::new(doc("ab検索cd ABCD\n".as_bytes()), false);

        let mut marked = |needle: &str| {
            let rows = pager.view(5, 5, Some(&fold(needle)));
            let marked = rows.iter().map(|row| {
                let graphemes = row.text.graphemes(true).enumerate();
                let found = |at| row.found.iter().any(|range| range.contains(&at));
                graphemes
                    .map(|(at, grapheme)| if found(at) { "^" } else { grapheme })
                    .collect::<String>()
            });
            marked.collect::<Vec<_>>()
        };

        assert_eq!(marked("索ＣＤ"), ["ab検", "^^^ ", "ABCD"]);
        assert_eq!(marked("cd a"), ["ab検", "索^^^", "^BCD"]);
        assert_eq!(marked("CD"), ["ab検", "索^^ ", "AB^^"]);
    }

    #[test]
    fn a_patch_leads_to_the_line_of_the_new_file() {
        let mut patch = Doc::new(Kind::Patch);
        patch.push(b"file a\n@@ -1,3 +1,3 @@\n one\n-two\n+2\n three\n@@ -9 +20,2 @@ fn\n+x\n y\n");

        let lines = [1, 2, 3, 4, 20, 21, 22].map(|number| patch.line_of(number));

        assert_eq!(
            lines,
            [Some(2), Some(4), Some(5), None, Some(7), Some(8), None]
        );
        assert_eq!(doc(b"no patch\n").line_of(1), None);
    }

    #[test]
    fn a_line_of_a_log_that_reports_a_failure_is_one() {
        let mut log = Doc::new(Kind::Log);
        log.push(
            b"test a ... ok\ntest b ... FAILED\nerror[E1]: no\nthread panicked at\nno error\n",
        );

        let failures: Vec<bool> = (0..log.len())
            .map(|line| log.line_kind(line) == LineKind::Failure)
            .collect();

        assert_eq!(failures, [false, true, true, true, false]);
    }

    #[test]
    fn a_styled_text_keeps_the_kind_of_each_line_also_where_a_line_is_split() {
        let long = "x".repeat(MAX_LINE + 10);
        let doc = Doc::styled([
            (LineKind::Waits, "first"),
            (LineKind::Plain, "a line\nbreak is a space"),
            (LineKind::Author, &long),
            (LineKind::Quiet, "last"),
        ]);

        // The long line is two, and both are of its kind.
        let kinds: Vec<LineKind> = (0..doc.len()).map(|line| doc.line_kind(line)).collect();
        assert_eq!(
            kinds,
            [
                LineKind::Waits,
                LineKind::Plain,
                LineKind::Author,
                LineKind::Author,
                LineKind::Quiet,
            ]
        );
        assert_eq!(doc.rows(1, 40), ["a line break is a space"]);
    }

    #[test]
    fn a_pager_keeps_its_place_when_it_shows_another_text() {
        let lines = |count: usize, mark: &str| {
            let lines: Vec<String> = (0..count).map(|line| format!("{mark} {line}")).collect();
            Doc::styled(lines.iter().map(|line| (LineKind::Plain, line.as_str())))
        };
        let mut pager = Pager::new(lines(50, "old"), false);
        view(&mut pager, 20, 5);
        pager.scroll(10);

        pager.replace(lines(50, "new"));

        assert_eq!(
            view(&mut pager, 20, 5),
            ["new 10", "new 11", "new 12", "new 13", "new 14"]
        );
        // A text that is shorter than the place keeps the end in view.
        pager.replace(lines(8, "short"));
        assert_eq!(
            view(&mut pager, 20, 5),
            ["short 3", "short 4", "short 5", "short 6", "short 7"]
        );
    }
}
