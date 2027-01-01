//! What is read from the computer to be shown: changes, logs, and texts.

use std::ops::Range;

use nook_app_model::clean::{self, one_line};
use nook_app_model::diff::{Change, FileDiff, Hunk, Line, LineKind, Patch};
use nook_app_model::nook_protocol::task_text::Stream;
use nook_app_model::notes::Side as NoteSide;
use nook_app_model::{Machine, TaskKey};

use crate::Problem;
use crate::board::count;

/// A phone needs no more of a log, and its end says why it failed.
const MOST_LOG_LINES: usize = 4_000;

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
    /// Instead of the rows.
    pub says: Option<String>,
    pub rows: Vec<RowView>,
    /// The row that the reason is about.
    pub about: Option<u32>,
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
        return says("Nothing is changed here.");
    }
    let files = patch.files.iter().map(|file| file_view(file, line));
    Shown::Changes {
        files: files.collect(),
    }
}

pub(crate) fn log(machine: &Machine, key: &TaskKey, step: &str) -> Result<Shown, Problem> {
    let mut parts = Vec::new();
    for (stream, name) in [(Stream::Stdout, "stdout"), (Stream::Stderr, "stderr")] {
        let mut lines = clean::log(&machine.log(key, step, stream, 0)?.bytes);
        if lines.is_empty() {
            continue;
        }
        let left_out = lines.len().saturating_sub(MOST_LOG_LINES);
        lines.drain(..left_out);
        parts.push(LogPart {
            name: Some(name.to_owned()),
            left_out: count(left_out),
            lines,
        });
    }
    if let [only] = &mut parts[..] {
        only.name = None;
    }
    if parts.is_empty() {
        return Ok(says("It printed nothing."));
    }
    Ok(Shown::Log { parts })
}

fn file_view(file: &FileDiff, line: Option<u32>) -> FileView {
    let change = match file.change {
        Change::Added => Some("New"),
        Change::Deleted => Some("Deleted"),
        Change::Renamed => Some("Renamed"),
        Change::Copied => Some("Copied"),
        Change::Modified => None,
    };
    let says = match &file.modes {
        _ if file.is_binary => Some("This is a binary file.".to_owned()),
        Some((old, new)) if file.hunks.is_empty() => Some(format!(
            "Only its mode changed, from {} to {}.",
            one_line(old),
            one_line(new)
        )),
        _ if file.hunks.is_empty() => Some("No line changed.".to_owned()),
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
    }
}

fn rows(hunk: &Hunk) -> Vec<RowView> {
    // Nothing is left of a deleted file, so its lines are the old ones.
    let first = if hunk.new_start == 0 {
        hunk.old_start
    } else {
        hunk.new_start
    };
    let text = format!("Line {first}  {}", hunk.heading);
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

    use super::{RowKind, Shown, changes};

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
}
