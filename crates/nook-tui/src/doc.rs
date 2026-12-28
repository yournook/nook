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
    /// Where each line that was given with its kind begins, for [`Kind::Styled`], and the
    /// columns that its rows after the first one are indented by.
    styles: Vec<(usize, LineKind, usize)>,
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
        self.add_hanging(kind, 0, text);
    }

    /// The same for a line whose rows after the first one are drawn `indent` columns further
    /// to the right. The indent is no part of the text, so nobody finds or copies it.
    pub(crate) fn add_hanging(&mut self, kind: LineKind, indent: usize, text: &str) {
        self.styles.push((self.bytes.len(), kind, indent));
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

    /// The kind and the indent that a line of a text of [`Kind::Styled`] was given with. The
    /// rest of a very long line has those of the whole.
    fn style(&self, line: usize) -> (LineKind, usize) {
        let start = self.starts[line];
        let next = self.styles.partition_point(|&(from, ..)| from <= start);
        let (_, kind, indent) = self.styles[next - 1];
        (kind, indent)
    }

    /// How far to the right the rows of a line after the first one are drawn. At least half
    /// of the `columns` is for the text.
    fn indent(&self, line: usize, columns: usize) -> usize {
        match self.kind {
            Kind::Styled => self.style(line).1.min(columns / 2),
            _ => 0,
        }
    }

    /// The rows of a line, at least one, each at most `columns` wide with its
    /// [indent](Self::indent), but for the spaces that hang after a row that is broken
    /// between words.
    fn rows(&self, line: usize, columns: usize) -> Vec<String> {
        let bytes = self.line(line);
        self.formatted.set(self.formatted.get() + bytes.len());
        let text = String::from_utf8_lossy(bytes).replace('\t', TAB);
        let mut rows = match self.breaks {
            Breaks::Anywhere => wrap(&text, columns, usize::MAX),
            Breaks::BetweenWords => {
                let mut rows = word_rows(&text, columns);
                let indent = self.indent(line, columns);
                if indent != 0 && !rows.is_empty() {
                    let rest = rows.split_off(1).concat();
                    rows.extend(word_rows(&rest, columns - indent));
                }
                rows
            }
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
            return self.style(line).0;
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
    /// How many columns are empty before its text.
    pub(crate) indent: usize,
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
            let hanging = self.doc.indent(line, columns);
            let mut next = 0;
            let all = wrapped.into_iter().zip(found).map(|(text, found)| {
                let from = next;
                next += text.graphemes(true).count();
                let indent = if from == 0 { 0 } else { hanging };
                Row {
                    line,
                    from,
                    indent,
                    text: fit_row(&text, columns - indent),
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
mod tests;
