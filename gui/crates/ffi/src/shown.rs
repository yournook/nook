//! What is read from the computer to be shown: changes, logs, and texts.

use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use nook_app_model::clean::one_line;
use nook_app_model::diff::{Change, FileDiff, Hunk, Line, LineKind, Patch};
use nook_app_model::log::GrowingLog;
use nook_app_model::nook_protocol::task_text::Stream;
use nook_app_model::notes::Side as NoteSide;
use nook_app_model::{Machine, TaskKey};
use nook_words::say;

use crate::Problem;
use crate::board::count;
use crate::computer::Computer;

/// Of all files together. A phone could not hold the largest changes.
const MOST_ROWS: usize = 20_000;
/// Before the row that a reason is about, if the first ones are left out.
const ROWS_BEFORE: usize = 100;

/// Of a file, next to its reason.
const ROWS_OF_EXCERPT: usize = 160;
/// Above the row that the reason is about, which has to be on the screen at once.
const ROWS_ABOVE: usize = 3;
/// Why a step failed is at the end of its log.
const LINES_OF_EXCERPT: usize = 16;

#[derive(Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Shown {
    Changes {
        files: Vec<FileView>,
    },
    Log {
        parts: Vec<LogPart>,
    },
    Text {
        text: String,
    },
    /// On GitHub. Only a person opens it.
    Page {
        url: String,
    },
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct LogPart {
    /// Only if there are several.
    pub name: Option<String>,
    /// How many lines before these are left out.
    pub left_out: u32,
    pub lines: Vec<String>,
    /// Next to a reason, the lines from here on are shown.
    pub excerpt_from: u32,
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct FileView {
    /// For a note.
    pub path: String,
    pub name: String,
    /// Such as `New`, if it is not only changed.
    pub change: Option<String>,
    pub added: u32,
    pub removed: u32,
    /// Why there are no rows, or not all of them.
    pub says: Option<String>,
    pub rows: Vec<RowView>,
    /// The row that the reason is about.
    pub about: Option<u32>,
    /// Next to the reason, the rows from here on are shown.
    pub excerpt_from: u32,
    /// The one after them.
    pub excerpt_to: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RowKind {
    /// Where the next lines are, with the text of Git.
    Place,
    Same,
    Added,
    Removed,
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct RowView {
    pub kind: RowKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub parts: Vec<TextPart>,
    /// The file ends here without a line break.
    pub lacks_newline: bool,
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct TextPart {
    pub text: String,
    /// Only if it is not the whole line that changed.
    pub is_changed: bool,
}

/// On which side of a change a note is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Side {
    Old,
    New,
}

impl From<Side> for NoteSide {
    fn from(side: Side) -> Self {
        match side {
            Side::Old => Self::Old,
            Side::New => Self::New,
        }
    }
}

impl From<NoteSide> for Side {
    fn from(side: NoteSide) -> Self {
        match side {
            NoteSide::Old => Self::Old,
            NoteSide::New => Self::New,
        }
    }
}

fn says(text: &str) -> Shown {
    Shown::Text {
        text: text.to_owned(),
    }
}

pub(crate) fn changes(patch: &Patch, line: Option<u32>) -> Shown {
    if patch.files.is_empty() {
        return says(say!("Nothing is changed here."));
    }
    let mut left = MOST_ROWS;
    let files = patch.files.iter().map(|file| {
        let mut view = file_view(file, line);
        keep_rows(&mut view, left);
        left -= view.rows.len();
        let (rows, about) = (view.rows.len(), view.about.map_or(0, |at| at as usize));
        let from = about.saturating_sub(ROWS_ABOVE);
        view.excerpt_from = count(from);
        view.excerpt_to = count(rows.min(from + ROWS_OF_EXCERPT));
        view
    });
    Shown::Changes {
        files: files.collect(),
    }
}

/// Leaves out what is more than `most`, and says so.
fn keep_rows(file: &mut FileView, most: usize) {
    let all = file.rows.len();
    if all <= most {
        return;
    }
    let about = file.about.map_or(0, |about| about as usize);
    let first = if about < most {
        0
    } else {
        about.saturating_sub(ROWS_BEFORE.min(most / 2))
    };
    file.rows.drain(..first);
    file.rows.truncate(most);
    let about = { file.about }.and_then(|about| about.checked_sub(count(first)));
    file.about = about.filter(|&about| (about as usize) < file.rows.len());
    file.says = Some(match file.rows.len() {
        0 => say!("This is too much to show here. Look at it on the computer.").to_owned(),
        shown => say!(
            "These are {shown} of {all} lines. The others are on the computer.",
            shown,
            all
        ),
    });
}

pub(crate) fn log(machine: &Machine, key: &TaskKey, step: &str) -> Result<Shown, Problem> {
    let mut log = GrowingLog::new(step);
    log.read(machine, key)?;
    Ok(log_view(&log))
}

fn log_view(log: &GrowingLog) -> Shown {
    let parts = log.streams().map(|(stream, tail)| {
        let lines = tail.lines();
        LogPart {
            name: Some(match stream {
                Stream::Stdout => "stdout".to_owned(),
                Stream::Stderr => "stderr".to_owned(),
            }),
            left_out: count(tail.left_out()),
            excerpt_from: count(lines.len().saturating_sub(LINES_OF_EXCERPT)),
            lines,
        }
    });
    let mut parts: Vec<LogPart> = parts.collect();
    if let [only] = &mut parts[..] {
        only.name = None;
    }
    if parts.is_empty() {
        return says(say!("It printed nothing."));
    }
    Shown::Log { parts }
}

/// Reads a log that is still written, each time only what is new.
#[derive(uniffi::Object)]
pub struct LogReader {
    computer: Arc<Computer>,
    task: TaskKey,
    log: Mutex<GrowingLog>,
}

impl LogReader {
    pub(crate) fn new(computer: Arc<Computer>, task: TaskKey, step: &str) -> Self {
        Self {
            computer,
            task,
            log: Mutex::new(GrowingLog::new(step)),
        }
    }
}

#[uniffi::export]
impl LogReader {
    /// `None` if nothing came since the last time. It blocks.
    pub fn read(&self) -> Result<Option<Shown>, Problem> {
        let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        let is_new = log.read(&self.computer.machine, &self.task)?;
        Ok(is_new.then(|| log_view(&log)))
    }
}

fn file_view(file: &FileDiff, line: Option<u32>) -> FileView {
    let change = match file.change {
        Change::Added => Some(say!("New")),
        Change::Deleted => Some(say!("Deleted")),
        Change::Renamed => Some(say!("Renamed")),
        Change::Copied => Some(say!("Copied")),
        Change::Modified => None,
    };
    let says = match &file.modes {
        _ if file.is_binary => Some(say!("This is a binary file.").to_owned()),
        Some((old, new)) if file.hunks.is_empty() => Some(say!(
            "Only its mode changed, from {old} to {new}.",
            old = one_line(old),
            new = one_line(new)
        )),
        _ if file.hunks.is_empty() => Some(say!("No line changed.").to_owned()),
        _ => None,
    };
    let about = line.and_then(|line| file.find(line)).map(|(hunk, line)| {
        // Each hunk has a row of its own before its lines.
        let before = file.hunks[..hunk].iter().map(|it| it.lines.len() + 1);
        count(before.sum::<usize>() + 1 + line)
    });
    FileView {
        path: file.path.clone(),
        name: file.name(),
        change: change.map(str::to_owned),
        added: count(file.added),
        removed: count(file.removed),
        says,
        rows: file.hunks.iter().flat_map(rows).collect(),
        about,
        excerpt_from: 0,
        excerpt_to: 0,
    }
}

fn rows(hunk: &Hunk) -> Vec<RowView> {
    // Nothing is left of a deleted file, so its lines are the old ones.
    let first = if hunk.new_start == 0 {
        hunk.old_start
    } else {
        hunk.new_start
    };
    let text = format!("{}  {}", say!("Line {first}", first), hunk.heading);
    let place = RowView {
        kind: RowKind::Place,
        old: None,
        new: None,
        parts: vec![TextPart {
            text: text.trim_end().to_owned(),
            is_changed: false,
        }],
        lacks_newline: false,
    };
    std::iter::once(place)
        .chain(hunk.lines.iter().map(row))
        .collect()
}

fn row(line: &Line) -> RowView {
    let mut parts = Vec::new();
    let mut at = 0;
    let mut push = |range: Range<usize>, is_changed| {
        if !range.is_empty() {
            let text = line.text[range].to_owned();
            parts.push(TextPart { text, is_changed });
        }
    };
    for mark in &line.marks {
        push(at..mark.start, false);
        push(mark.clone(), true);
        at = mark.end;
    }
    push(at..line.text.len(), false);
    RowView {
        kind: match line.kind {
            LineKind::Context => RowKind::Same,
            LineKind::Added => RowKind::Added,
            LineKind::Removed => RowKind::Removed,
        },
        old: line.old,
        new: line.new,
        parts,
        lacks_newline: line.lacks_newline,
    }
}

#[cfg(test)]
mod tests {
    use nook_app_model::diff::Patch;

    use super::{MOST_ROWS, RowKind, Shown, changes};

    #[test]
    fn the_row_of_a_reason_is_found_behind_the_rows_of_the_places() {
        let patch = Patch::parse(
            b"diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-one\n+two\n\
              @@ -9,2 +9,2 @@ fn b\n same\n-x(1)\n+x(2)\n",
        );
        let Shown::Changes { files } = changes(&patch, Some(10)) else {
            panic!("it is a change");
        };
        let file = &files[0];
        let row = &file.rows[file.about.unwrap() as usize];
        assert_eq!((row.kind, row.new), (RowKind::Added, Some(10)));
        let text: String = row.parts.iter().map(|it| it.text.as_str()).collect();
        assert_eq!(text, "x(2)");
        assert!(
            row.parts
                .iter()
                .any(|it| it.is_changed && it.text.contains('2'))
        );
    }

    #[test]
    fn an_excerpt_begins_right_above_the_row_of_the_reason() {
        let added = "+x\n".repeat(400);
        let patch = format!("diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -0,0 +1,400 @@\n{added}");
        let patch = Patch::parse(patch.as_bytes());
        let excerpt = |line| {
            let Shown::Changes { files } = changes(&patch, line) else {
                panic!("it is a change");
            };
            (files[0].excerpt_from, files[0].about, files[0].excerpt_to)
        };
        assert_eq!(excerpt(Some(100)), (97, Some(100), 257));
        assert_eq!(excerpt(Some(2)), (0, Some(2), 160));
        assert_eq!(excerpt(Some(400)), (397, Some(400), 401));
        assert_eq!(excerpt(None), (0, None, 160));
    }

    #[test]
    fn of_very_large_changes_the_row_of_the_reason_is_there() {
        let lines = MOST_ROWS + 500;
        let added = "+x\n".repeat(lines);
        let patch = Patch::parse(
            format!(
                "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -0,0 +1,{lines} @@\n{added}\
                 diff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -1 +1 @@\n-one\n+two\n"
            )
            .as_bytes(),
        );
        let about = u32::try_from(MOST_ROWS + 200).unwrap();
        let Shown::Changes { files } = changes(&patch, Some(about)) else {
            panic!("it is a change");
        };
        let row = &files[0].rows[files[0].about.unwrap() as usize];
        assert_eq!(row.new, Some(about));
        assert!(files[0].says.is_some());

        let Shown::Changes { files } = changes(&patch, None) else {
            panic!("it is a change");
        };
        assert_eq!(files[0].rows.len(), MOST_ROWS);
        assert!(files[1].rows.is_empty() && files[1].says.is_some());
    }
}
