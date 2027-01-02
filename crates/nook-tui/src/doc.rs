//! Long text that is read in part: a log, a patch, or a prompt.
//!
//! Only the lines that are drawn are turned into text, escaped, and wrapped, so a drawing costs the
//! same for ten lines and for 100,000. A line that is very long is kept as several ones, so that it
//! costs no more either.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::ops::Range;

use nook_client::text::{lines, one_line};
use nook_protocol::line_note::Side;
use nook_protocol::task_log::reports_failure;

use crate::details::operations::REFUSED;
use crate::text::{fit, fit_row, fold, word_rows, wrap};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;

/// In bytes. What follows is shown as another line.
const MAX_LINE: usize = 4096;

const TAB: &str = "    ";

/// The columns before a note on a line.
const NOTE_INDENT: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Plain,
    Log,
    Patch,
    /// What [`rows`](crate::details::operations::rows) gives.
    Operations,
    /// With kinds of their own, as in [`Doc::add`].
    Styled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Breaks {
    /// For a log or a patch, where each column counts.
    Anywhere,
    /// For what a person or an agent wrote in sentences.
    BetweenWords,
    /// A line is one row, and what does not fit is cut off.
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineKind {
    Plain,
    Added,
    Removed,
    Hunk,
    File,
    /// Something went wrong.
    Failure,
    /// Something waits for the user.
    Waits,
    /// It names a person.
    Author,
    Quiet,
    Heading,
}

#[derive(Debug, Clone)]
pub(crate) struct Doc {
    kind: Kind,
    breaks: Breaks,
    bytes: Vec<u8>,
    /// The last one may be empty and not begun yet.
    starts: Vec<usize>,
    /// How many bytes were turned into text so far, for a test.
    formatted: Cell<usize>,
    /// For [`Kind::Styled`]: where each line begins, and by how many columns its rows after the
    /// first one are indented.
    styles: Vec<(usize, LineKind, usize)>,
    /// What a person wrote on a line. It is drawn below the line and is no part of the text.
    notes: BTreeMap<usize, String>,
}

/// Which line of a file it is, in a patch of that file.
pub(crate) type LineOf = (Side, u32);

impl Doc {
    pub(crate) fn new(kind: Kind) -> Self {
        Self {
            kind,
            breaks: Breaks::Anywhere,
            bytes: Vec::new(),
            starts: vec![0],
            formatted: Cell::new(0),
            styles: Vec::new(),
            notes: BTreeMap::new(),
        }
    }

    pub(crate) fn styled<'a>(lines: impl IntoIterator<Item = (LineKind, &'a str)>) -> Self {
        let mut doc = Self::new(Kind::Styled);
        for (kind, text) in lines {
            doc.add(kind, text);
        }
        doc
    }

    /// For sentences, which are broken between words.
    pub(crate) fn written(lines: &[(LineKind, String)]) -> Self {
        let lines = lines.iter().map(|(kind, text)| (*kind, text.as_str()));
        Self::styled(lines).broken(Breaks::BetweenWords)
    }

    /// The same text with other breaks.
    pub(crate) fn broken(self, breaks: Breaks) -> Self {
        Self { breaks, ..self }
    }

    pub(crate) fn add(&mut self, kind: LineKind, text: &str) {
        self.add_hanging(kind, 0, text);
    }

    /// The rows after the first one are drawn `indent` columns further to the right. The indent is
    /// no part of the text, so nobody finds or copies it.
    pub(crate) fn add_hanging(&mut self, kind: LineKind, indent: usize, text: &str) {
        self.styles.push((self.bytes.len(), kind, indent));
        self.push(text.replace('\n', " ").as_bytes());
        self.push(b"\n");
    }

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

    /// `needle` is folded already. A line is looked at as it is drawn.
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

    /// For a patch of one file. A line that both files have is one of the new one.
    fn places(&self) -> impl Iterator<Item = (usize, LineOf)> {
        let mut next = None;
        let begins = |line: &usize| *line == 0 || !self.goes_on(line - 1);
        (0..self.len()).filter(begins).filter_map(move |line| {
            let bytes = self.line(line);
            if bytes.starts_with(b"@@") {
                next = starts(bytes);
                return None;
            }
            let (old, new) = next.as_mut()?;
            let place = match bytes.first() {
                Some(b'-') => (Side::Old, *old),
                Some(b' ' | b'+') => (Side::New, *new),
                _ => return None,
            };
            *old += u32::from(!bytes.starts_with(b"+"));
            *new += u32::from(!bytes.starts_with(b"-"));
            Some((line, place))
        })
    }

    fn line_of(&self, place: LineOf) -> Option<usize> {
        let mut places = self.places();
        places.find(|(_, of)| *of == place).map(|(line, _)| line)
    }

    /// Replaces those that are there. One on a line that the patch does not have is left out.
    pub(crate) fn put_notes(&mut self, notes: &[(LineOf, String)]) {
        let mut notes = notes.to_vec();
        notes.retain(|(_, text)| !text.is_empty());
        let at = |(place, text): (LineOf, String)| Some((self.line_of(place)?, text));
        self.notes = notes.into_iter().filter_map(at).collect();
    }

    fn note_rows(&self, line: usize, columns: usize) -> Vec<String> {
        let room = columns.saturating_sub(NOTE_INDENT).max(1);
        let text = self.notes.get(&line).map_or("", String::as_str);
        text.lines().flat_map(|it| word_rows(it, room)).collect()
    }

    /// In rows, with the note below it.
    fn height(&self, line: usize, columns: usize) -> usize {
        self.rows(line, columns).len() + self.note_rows(line, columns).len()
    }

    /// For a text of [`Kind::Styled`]. The rest of a very long line has those of the whole.
    fn style(&self, line: usize) -> (LineKind, usize) {
        let start = self.starts[line];
        let next = self.styles.partition_point(|&(from, ..)| from <= start);
        let (_, kind, indent) = self.styles[next - 1];
        (kind, indent)
    }

    /// At least half of the `columns` is for the text.
    fn indent(&self, line: usize, columns: usize) -> usize {
        match self.kind {
            Kind::Styled => self.style(line).1.min(columns / 2),
            _ => 0,
        }
    }

    /// At least one, each at most `columns` wide with its [indent](Self::indent), but for the
    /// spaces that hang after a row that is broken between words.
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

    /// For copying a line. A tab is in the first of the spaces that it is drawn as, and the others
    /// are empty. Blanks at the end are not drawn, but belong to the text.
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

    /// Whether the next line is only the rest of this very long one.
    pub(crate) fn goes_on(&self, line: usize) -> bool {
        let next = self.starts.get(line + 1);
        next.is_some_and(|&next| next < self.bytes.len() && self.bytes[next - 1] != b'\n')
    }

    /// The rest of a very long line is what its beginning is.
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

/// Where a hunk begins in the old and in the new file.
fn starts(header: &[u8]) -> Option<(u32, u32)> {
    let header = String::from_utf8_lossy(&header[..header.len().min(64)]);
    let start = |sign: char| {
        let part = header.split(' ').find_map(|part| part.strip_prefix(sign))?;
        part.split(',').next()?.parse().ok()
    };
    Some((start('-')?, start('+')?))
}

/// The places of `needle` in `rows`, which are one line: a match can go over the end of a row.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    line: usize,
    row: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Top {
    At(Place),
    /// The end stays in view when more text comes.
    End,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) line: usize,
    /// The graphemes of the line in the rows before.
    pub(crate) from: usize,
    pub(crate) indent: usize,
    pub(crate) text: String,
    /// The graphemes that were looked for.
    pub(crate) found: Vec<Range<usize>>,
    /// Of what a person wrote on the line, which comes after all of it.
    pub(crate) is_note: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Pager {
    pub(crate) doc: Doc,
    top: Top,
    size: (usize, usize),
    /// The first and the last line of the last drawing.
    shown: (usize, usize),
    found: Option<usize>,
    about: Option<usize>,
    /// The line that a note is to be written on, while the person chooses it.
    chosen: Option<usize>,
    wanted: Option<usize>,
}

impl Pager {
    pub(crate) fn new(doc: Doc, at_the_end: bool) -> Self {
        let mut pager = Self {
            doc,
            top: Top::End,
            size: (1, 1),
            shown: (0, 0),
            found: None,
            about: None,
            chosen: None,
            wanted: None,
        };
        if !at_the_end {
            pager.go_to_start();
        }
        pager
    }

    /// The user stays where they were.
    pub(crate) fn replace(&mut self, doc: Doc) {
        self.doc = doc;
        (self.found, self.about, self.chosen, self.wanted) = (None, None, None, None);
        self.shown = (0, 0);
    }

    /// What was the line at the top is now the line that `moved` gives for it.
    pub(crate) fn replace_and_move(&mut self, doc: Doc, moved: impl FnOnce(usize) -> usize) {
        let Place { line, row } = self.place();
        self.replace(doc);
        let line = moved(line);
        // The line can have become shorter.
        let last = match self.doc.len() {
            len if line < len => self.doc.height(line, self.size.0) - 1,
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

    /// To a line of a patch.
    pub(crate) fn lead_to(&mut self, place: LineOf) {
        self.about = self.doc.line_of(place);
        self.wanted = self.about;
    }

    /// To the one after that which it was led to last, or before it, and goes round.
    pub(crate) fn lead_on(&mut self, places: &[LineOf], forward: bool) {
        let count = places.len();
        let is_here = |place: &LineOf| self.doc.line_of(*place) == self.about;
        let at = places.iter().position(is_here).unwrap_or(0);
        let next = if forward {
            at + 1
        } else {
            at + count.max(1) - 1
        };
        if let Some(place) = places.get(next % count.max(1)) {
            self.lead_to(*place);
        }
    }

    fn marked(&self) -> Option<usize> {
        self.chosen.or(self.found).or(self.about)
    }

    pub(crate) fn points_at(&self, line: usize) -> bool {
        self.marked() == Some(line)
    }

    /// Begins with the marked line if it is in view, or else with the first one in view that can
    /// have a note. Nothing is chosen in a patch without lines.
    pub(crate) fn choose_a_line(&mut self) {
        let (first, last) = self.shown;
        let marked = self.marked().filter(|line| (first..=last).contains(line));
        let from = marked.unwrap_or(first);
        let mut lines = self.doc.places().map(|(line, _)| line);
        self.chosen = lines.find(|&line| line >= from);
    }

    /// Of the chosen line, while the person chooses one.
    pub(crate) fn chosen_place(&self) -> Option<LineOf> {
        let chosen = self.chosen?;
        let mut places = self.doc.places();
        places.find(|(line, _)| *line == chosen).map(|(_, of)| of)
    }

    /// Without the sign in front of it.
    pub(crate) fn chosen_code(&self) -> String {
        let line = self
            .chosen
            .map_or_else(Vec::new, |line| self.doc.cells(line));
        line.iter().skip(1).map(String::as_str).collect()
    }

    pub(crate) fn stop_choosing(&mut self) {
        self.chosen = None;
    }

    /// To the next line that can have a note, or the one before, as long as there is one.
    pub(crate) fn step_line(&mut self, forward: bool) {
        let Some(chosen) = self.chosen else {
            return;
        };
        let next = {
            let mut lines = self.doc.places().map(|(line, _)| line);
            if forward {
                lines.find(|&line| line > chosen)
            } else {
                lines.take_while(|&line| line < chosen).last()
            }
        };
        self.choose(next.unwrap_or(chosen));
    }

    /// The one in this row of what was drawn last, if it can have a note.
    pub(crate) fn choose_row(&mut self, row: usize) {
        let (columns, rows) = self.size;
        let shown = self.view(columns, rows, None);
        let line = shown.get(row).map(|row| row.line);
        let can_be = self.doc.places().any(|(it, _)| Some(it) == line);
        if let Some(line) = line.filter(|_| can_be) {
            self.choose(line);
        }
    }

    fn choose(&mut self, line: usize) {
        self.chosen = Some(line);
        let (first, last) = self.shown;
        if !(first..=last).contains(&line) {
            self.wanted = Some(line);
            self.shown = (line, line);
        }
    }

    /// Some lines above `line` are in view too.
    fn above(&self, mut line: usize) -> Place {
        let (columns, rows) = self.size;
        let mut room = rows / 3;
        while line > 0 {
            let height = self.doc.height(line - 1, columns);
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

    /// Begins at the line that was found last, or at the top if that is not in view, and goes
    /// round. `needle` is folded already. Returns whether there is one.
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

    /// `needle` is folded already.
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
            let notes = self.doc.note_rows(line, columns);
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
                    is_note: false,
                }
            });
            let notes = notes.into_iter().map(|text| Row {
                line,
                from: 0,
                indent: NOTE_INDENT.min(columns.saturating_sub(1)),
                text,
                found: Vec::new(),
                is_note: true,
            });
            let all = all.chain(notes);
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

    fn last_place(&self) -> Place {
        let (columns, rows) = self.size;
        let mut left = rows;
        for line in (0..self.doc.len()).rev() {
            let height = self.doc.height(line, columns);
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

    pub(crate) fn shows_its_end(&self) -> bool {
        self.place() == self.last_place()
    }

    /// Moving to the end stays there when more text comes.
    pub(crate) fn scroll(&mut self, by: isize) {
        let (columns, last) = (self.size.0, self.last_place());
        let mut place = self.place();
        for _ in 0..by.unsigned_abs() {
            if by > 0 {
                if place >= last {
                    break;
                }
                place.row += 1;
                if place.row >= self.doc.height(place.line, columns) {
                    place = Place {
                        line: place.line + 1,
                        row: 0,
                    };
                }
            } else if place.row > 0 {
                place.row -= 1;
            } else if place.line > 0 {
                let line = place.line - 1;
                let row = self.doc.height(line, columns) - 1;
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

    pub(crate) fn half_page(&mut self, down: bool) {
        let half = isize::try_from(self.size.1 / 2).unwrap_or(1).max(1);
        self.scroll(if down { half } else { -half });
    }

    /// For the text of a dialog that is not shown beside another part.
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
