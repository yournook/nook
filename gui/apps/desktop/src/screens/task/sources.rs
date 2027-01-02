//! What stands in the lines of the evidence: a diff, in one column or in two, a log, or a text.

use std::ops::Range;
use std::sync::Arc;

use gpui::{AnyElement, SharedString};
use nook_app_model::diff::{FileDiff, LineKind, Patch};
use nook_app_model::log::GrowingLog;
use nook_app_model::nook_protocol::task_log::reports_failure;
use nook_app_model::notes::LinePlace;
use nook_words::say;

use crate::ui::lines::{Cell, Line, Side, Source};
use crate::ui::theme::Theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// The name of a file, if several are shown.
    File(usize),
    /// Why there are no lines.
    Without(usize),
    Hunk {
        file: usize,
        hunk: usize,
    },
    Line {
        file: usize,
        hunk: usize,
        line: usize,
    },
    Pair {
        file: usize,
        hunk: usize,
        old: Option<usize>,
        new: Option<usize>,
    },
}

/// Draws what stands under a row, such as a note.
pub type Below = Box<dyn Fn(usize) -> Option<AnyElement>>;

pub struct Diff {
    pub patch: Arc<Patch>,
    rows: Vec<Row>,
    /// In place of the name of each file, and why it has no lines.
    headings: Vec<(SharedString, Option<SharedString>)>,
    /// The rows that the reason is about.
    pub marked: Range<usize>,
    pub takes_notes: bool,
    pub below: Below,
}

impl Diff {
    /// `place` is the file and the line of it that the reason is about.
    #[must_use]
    pub fn new(patch: Arc<Patch>, is_split: bool, place: Option<(&str, u32)>) -> Self {
        let rows = rows(&patch, is_split, patch.files.len() > 1);
        let marked = place.and_then(|(path, line)| marked(&patch, &rows, path, line));
        Self {
            patch,
            rows,
            headings: Vec::new(),
            marked: marked.unwrap_or_default(),
            takes_notes: false,
            below: Box::new(|_| None),
        }
    }

    /// Each file with something else than its name, also if there is only one.
    #[must_use]
    pub fn with_headings(
        patch: Arc<Patch>,
        headings: Vec<(SharedString, Option<SharedString>)>,
    ) -> Self {
        let rows = rows(&patch, false, true);
        Self {
            rows,
            headings,
            ..Self::new(patch, false, None)
        }
    }

    /// The file and the line in it, for a note.
    #[must_use]
    pub fn place(&self, row: usize) -> Option<LinePlace> {
        let (file, hunk, line) = match *self.rows.get(row)? {
            Row::Line { file, hunk, line } => (file, hunk, line),
            Row::Pair {
                file,
                hunk,
                old,
                new,
            } => (file, hunk, new.or(old)?),
            Row::File(_) | Row::Without(_) | Row::Hunk { .. } => return None,
        };
        let file = &self.patch.files[file];
        let (side, line) = file.hunks[hunk].lines[line].place()?;
        let path = file.path.clone();
        Some(LinePlace { path, line, side })
    }

    fn line_cell(
        &self,
        (file, hunk, line): (usize, usize, usize),
        theme: &Theme,
        is_split: bool,
    ) -> Cell {
        let line = &self.patch.files[file].hunks[hunk].lines[line];
        let (sign, color, background, word) = match line.kind {
            LineKind::Context => (' ', theme.body, None, theme.marked),
            LineKind::Added => ('+', theme.green, Some(theme.added), theme.added_word),
            LineKind::Removed => ('-', theme.red, Some(theme.removed), theme.removed_word),
        };
        let numbers = match (is_split, line.kind) {
            (false, _) => vec![line.old, line.new],
            (true, LineKind::Removed) => vec![line.old],
            (true, LineKind::Added | LineKind::Context) => vec![line.new],
        };
        Cell {
            numbers,
            sign: (!is_split).then_some(sign),
            text: line.text.clone().into(),
            words: line.marks.iter().map(|mark| (mark.clone(), word)).collect(),
            color,
            background,
            ..Cell::default()
        }
    }
}

fn rows(patch: &Patch, is_split: bool, names_files: bool) -> Vec<Row> {
    let mut rows = Vec::new();
    for (file, diff) in patch.files.iter().enumerate() {
        if names_files {
            rows.push(Row::File(file));
        }
        if diff.hunks.is_empty() {
            rows.push(Row::Without(file));
        }
        for (hunk, lines) in diff.hunks.iter().enumerate() {
            rows.push(Row::Hunk { file, hunk });
            let lines = &lines.lines;
            if !is_split {
                rows.extend((0..lines.len()).map(|line| Row::Line { file, hunk, line }));
                continue;
            }
            let mut at = 0;
            while at < lines.len() {
                if lines[at].kind == LineKind::Context {
                    rows.push(Row::Pair {
                        file,
                        hunk,
                        old: Some(at),
                        new: Some(at),
                    });
                    at += 1;
                    continue;
                }
                let count = |from: usize, kind| {
                    lines[from..]
                        .iter()
                        .take_while(|line| line.kind == kind)
                        .count()
                };
                let removed = count(at, LineKind::Removed);
                let added = count(at + removed, LineKind::Added);
                rows.extend((0..removed.max(added)).map(|row| Row::Pair {
                    file,
                    hunk,
                    old: (row < removed).then_some(at + row),
                    new: (row < added).then_some(at + removed + row),
                }));
                at += removed + added;
            }
        }
    }
    rows
}

/// The change at the line. What was removed stands right before the line that has its number now.
fn marked(patch: &Patch, rows: &[Row], name: &str, line: u32) -> Option<Range<usize>> {
    let at = patch.files.iter().position(|file| file.path == name)?;
    let (in_hunk, found) = patch.files[at].find(line)?;
    let is_changed = |row: &Row| match *row {
        Row::Line { file, hunk, line } => {
            patch.files[file].hunks[hunk].lines[line].kind != LineKind::Context
        }
        Row::Pair { old, new, .. } => old != new,
        Row::File(_) | Row::Without(_) | Row::Hunk { .. } => false,
    };
    let row = rows.iter().position(|row| match *row {
        Row::Line { file, hunk, line } => (file, hunk, line) == (at, in_hunk, found),
        Row::Pair {
            file, hunk, new, ..
        } => (file, hunk, new) == (at, in_hunk, Some(found)),
        Row::File(_) | Row::Without(_) | Row::Hunk { .. } => false,
    })?;
    let before = rows[..row]
        .iter()
        .rev()
        .take_while(|row| is_changed(row))
        .count();
    let after = rows[row..].iter().take_while(|row| is_changed(row)).count();
    Some(match (before, after) {
        (0, 0) => row..row + 1,
        _ => row - before..row + after,
    })
}

fn why_without(file: &FileDiff) -> String {
    match &file.modes {
        _ if file.is_binary => say!("A binary file, which has no lines to show.").to_owned(),
        Some((before, now)) => say!(
            "Only its mode changed, from {before} to {now}.",
            before,
            now
        ),
        None => say!("It has no changed lines.").to_owned(),
    }
}

impl Source for Diff {
    fn count(&self) -> usize {
        self.rows.len()
    }

    fn line(&self, at: usize, theme: &Theme) -> Line {
        let whole = |text: String, color, background, is_strong| Cell {
            text: text.into(),
            color,
            background,
            is_strong,
            ..Cell::default()
        };
        let cells = match self.rows[at] {
            Row::File(at) => {
                let file = &self.patch.files[at];
                let heading = self
                    .headings
                    .get(at)
                    .map(|(heading, _)| heading.to_string());
                let text = heading.unwrap_or_else(|| {
                    format!("{}  +{} −{}", file.name(), file.added, file.removed)
                });
                vec![whole(text, theme.ink, Some(theme.card_hover), true)]
            }
            Row::Without(file) => {
                let why = self.headings.get(file).and_then(|(_, why)| why.as_ref());
                let why =
                    why.map_or_else(|| why_without(&self.patch.files[file]), ToString::to_string);
                vec![Cell {
                    is_prose: true,
                    ..whole(why, theme.muted, None, false)
                }]
            }
            Row::Hunk { file, hunk } => {
                let hunk = &self.patch.files[file].hunks[hunk];
                let text = {
                    let place = say!("line {number}", number = hunk.new_start);
                    format!("@@ {place} @@ {}", hunk.heading)
                };
                vec![whole(text, theme.cyan, None, false)]
            }
            Row::Line { file, hunk, line } => {
                vec![self.line_cell((file, hunk, line), theme, false)]
            }
            Row::Pair {
                file,
                hunk,
                old,
                new,
            } => {
                let empty = || Cell {
                    numbers: vec![None],
                    color: theme.dim,
                    background: Some(theme.card_hover.opacity(0.6)),
                    ..Cell::default()
                };
                let cell = |line: Option<usize>, is_old: bool| match line {
                    Some(line) => {
                        let mut cell = self.line_cell((file, hunk, line), theme, true);
                        if is_old {
                            cell.numbers = vec![self.patch.files[file].hunks[hunk].lines[line].old];
                        }
                        cell
                    }
                    None => empty(),
                };
                vec![cell(old, true), cell(new, false)]
            }
        };
        Line {
            cells,
            is_marked: self.marked.contains(&at),
            takes_note: self.takes_notes && self.place(at).is_some(),
        }
    }

    fn text(&self, at: usize, side: Side) -> Option<SharedString> {
        let line = |file: usize, hunk: usize, line: usize| {
            SharedString::from(self.patch.files[file].hunks[hunk].lines[line].text.clone())
        };
        match self.rows[at] {
            Row::Line {
                file,
                hunk,
                line: at,
            } => (side == Side::Right).then(|| line(file, hunk, at)),
            Row::Pair {
                file,
                hunk,
                old,
                new,
            } => {
                let at = if side == Side::Left { old } else { new };
                at.map(|at| line(file, hunk, at))
            }
            // Nobody wants to copy them, but what is selected goes over them.
            Row::File(_) | Row::Without(_) | Row::Hunk { .. } => None,
        }
    }

    fn below(&self, at: usize) -> Option<AnyElement> {
        (self.below)(at)
    }
}

/// Lines that nobody can write a note on.
pub struct Text {
    lines: Vec<(SharedString, Kind)>,
    marked: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Output,
    Failure,
    Prose,
    Heading,
}

impl Text {
    #[must_use]
    pub fn prose(text: &str) -> Self {
        let lines = text
            .lines()
            .map(|line| (line.to_owned().into(), Kind::Prose));
        Self {
            lines: lines.collect(),
            marked: None,
        }
    }

    #[must_use]
    pub fn of(lines: Vec<(SharedString, Kind)>) -> Self {
        Self {
            lines,
            marked: None,
        }
    }

    /// `marks_failure` if it is of a step that failed: another one can speak of errors too.
    #[must_use]
    pub fn log(log: &GrowingLog, marks_failure: bool) -> Self {
        let mut all = Self::of(Vec::new());
        for (_, tail) in log.streams() {
            all.lines.extend(match tail.left_out() {
                0 => None,
                count => {
                    let says = say!(
                        one "{count} line before this is left out",
                        many "{count} lines before this are left out",
                        count = count
                    );
                    Some((says.into(), Kind::Heading))
                }
            });
            all.add_output(tail.lines(), marks_failure);
        }
        all
    }

    fn add_output(&mut self, lines: Vec<String>, marks_failure: bool) {
        let lines = lines.into_iter().map(|line| {
            let is_failure = marks_failure && reports_failure(line.as_bytes());
            (
                line.into(),
                if is_failure {
                    Kind::Failure
                } else {
                    Kind::Output
                },
            )
        });
        self.lines.extend(lines);
        let mut lines = self.lines.iter();
        self.marked = lines.position(|(_, kind)| *kind == Kind::Failure);
    }

    /// The first line that says what failed.
    #[must_use]
    pub fn marked(&self) -> Option<usize> {
        self.marked
    }
}

impl Source for Text {
    fn count(&self) -> usize {
        self.lines.len()
    }

    fn line(&self, at: usize, theme: &Theme) -> Line {
        let (text, kind) = &self.lines[at];
        let color = match kind {
            Kind::Output => theme.muted,
            Kind::Failure => theme.red,
            Kind::Prose => theme.body,
            Kind::Heading => theme.ink,
        };
        let cell = Cell {
            text: text.clone(),
            color,
            is_prose: *kind == Kind::Prose,
            is_strong: *kind == Kind::Heading,
            ..Cell::default()
        };
        Line {
            cells: vec![cell],
            is_marked: self.marked == Some(at),
            takes_note: false,
        }
    }

    fn text(&self, at: usize, side: Side) -> Option<SharedString> {
        (side == Side::Right).then(|| self.lines[at].0.clone())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use nook_app_model::diff::Patch;
    use nook_app_model::notes::Side as NoteSide;

    use super::{Diff, Row, Text};
    use crate::ui::lines::{Side, Source as _};

    const PATCH: &str = "\
diff --git a/a.ts b/a.ts
index 1..2 100644
--- a/a.ts
+++ b/a.ts
@@ -4,7 +4,4 @@ describe(\"login\", () => {
 one
-two
-three
-four
 five
-six
+SIX
 seven
";

    fn diff(is_split: bool, line: u32) -> Diff {
        Diff::new(
            Arc::new(Patch::parse(PATCH.as_bytes())),
            is_split,
            Some(("a.ts", line)),
        )
    }

    #[test]
    fn what_was_removed_is_marked_by_the_line_that_has_its_number_now() {
        let marked = |is_split, line| {
            let diff = diff(is_split, line);
            let marked = diff.marked.clone();
            marked
                .map(|row| {
                    let text = |side| diff.text(row, side).unwrap_or_default().to_string();
                    (text(Side::Left), text(Side::Right))
                })
                .collect::<Vec<_>>()
        };
        let removed = ["two", "three", "four"].map(str::to_owned);
        assert_eq!(
            marked(false, 5),
            removed.clone().map(|it| (String::new(), it))
        );
        assert_eq!(marked(true, 5), removed.map(|it| (it, String::new())));
        let pair = |old: &str, new: &str| (old.to_owned(), new.to_owned());
        assert_eq!(marked(false, 6), [pair("", "six"), pair("", "SIX")]);
        assert_eq!(marked(true, 6), [pair("six", "SIX")]);
        assert_eq!(marked(false, 4), [pair("", "one")]);
    }

    #[test]
    fn beside_each_other_a_change_has_as_many_rows_as_its_longer_side() {
        let diff = diff(true, 99);
        assert!(diff.marked.is_empty());
        let pairs = diff.rows.iter().filter_map(|row| match *row {
            Row::Pair { old, new, .. } => Some((old, new)),
            _ => None,
        });
        let expected = [
            (Some(0), Some(0)),
            (Some(1), None),
            (Some(2), None),
            (Some(3), None),
            (Some(4), Some(4)),
            (Some(5), Some(6)),
            (Some(7), Some(7)),
        ];
        assert_eq!(pairs.collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_note_is_on_the_new_line_unless_that_is_gone() {
        let diff = diff(true, 99);
        let places: Vec<_> = (0..diff.count())
            .map(|row| diff.place(row).map(|it| (it.side, it.line)))
            .collect();
        let new = |line| Some((NoteSide::New, line));
        let old = |line| Some((NoteSide::Old, line));
        assert_eq!(
            places,
            [None, new(4), old(5), old(6), old(7), new(5), new(6), new(7)]
        );
    }

    #[test]
    fn only_a_log_of_a_step_that_failed_has_a_first_failure() {
        let marked = |marks_failure| {
            let mut text = Text::of(Vec::new());
            let lines = ["ok 1", "error: one", "error: two"];
            text.add_output(lines.map(str::to_owned).into(), marks_failure);
            text.marked()
        };
        assert_eq!((marked(true), marked(false)), (Some(1), None));
    }
}
