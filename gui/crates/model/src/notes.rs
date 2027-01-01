//! What a person writes on lines of a diff, and the rejection that it becomes.

use serde::{Deserialize, Serialize};

use crate::diff::Line;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// A line that the task removed, with its number from before.
    Old,
    New,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub path: String,
    pub side: Side,
    pub line: u32,
    pub text: String,
}

/// Those of one run of a task: the lines of the next run are others.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Notes {
    /// Ordered by where they are, and none is blank.
    notes: Vec<Note>,
}

impl Line {
    /// Where a note on this line is.
    #[must_use]
    pub fn place(&self) -> Option<(Side, u32)> {
        let new = self.new.map(|line| (Side::New, line));
        new.or_else(|| self.old.map(|line| (Side::Old, line)))
    }
}

impl Notes {
    fn find(&self, path: &str, (side, line): (Side, u32)) -> Result<usize, usize> {
        let of = (path, line, side);
        self.notes
            .binary_search_by(|it| (it.path.as_str(), it.line, it.side).cmp(&of))
    }

    /// Replaces the one that is there. A blank text removes it.
    pub fn write(&mut self, path: &str, place: (Side, u32), text: &str) {
        let text = text.trim().to_owned();
        match self.find(path, place) {
            Ok(at) if text.is_empty() => drop(self.notes.remove(at)),
            Ok(at) => self.notes[at].text = text,
            Err(_) if text.is_empty() => {}
            Err(at) => {
                let (side, line) = place;
                let path = path.to_owned();
                let note = Note {
                    path,
                    side,
                    line,
                    text,
                };
                self.notes.insert(at, note);
            }
        }
    }

    #[must_use]
    pub fn on(&self, path: &str, place: (Side, u32)) -> Option<&str> {
        let at = self.find(path, place).ok()?;
        Some(&self.notes[at].text)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Note> {
        self.notes.iter()
    }

    /// Those that were not there `before`, or not with these words.
    #[must_use]
    pub fn since(&self, before: &Self) -> Self {
        let is_new = |note: &&Note| !before.notes.contains(note);
        Self {
            notes: self.iter().filter(is_new).cloned().collect(),
        }
    }

    #[must_use]
    pub fn count_in(&self, path: &str) -> usize {
        self.iter().filter(|note| note.path == path).count()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.notes.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.notes.is_empty()
    }

    pub fn clear(&mut self) {
        self.notes.clear();
    }

    /// The reason of a rejection: a line `path:line  note` for each, which is what the agent gets.
    #[must_use]
    pub fn reason(&self) -> String {
        let lines = self.iter().map(|note| {
            let before = match note.side {
                Side::Old => " (removed)",
                Side::New => "",
            };
            // So that a note of several lines does not look like several notes.
            let text = note.text.lines().collect::<Vec<_>>().join("\n  ");
            format!("{}:{}{before}  {text}", note.path, note.line)
        });
        lines.collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::{Notes, Side};

    #[test]
    fn the_reason_has_a_line_for_each_note_in_the_order_of_the_files() {
        let mut notes = Notes::default();
        notes.write("src/b.rs", (Side::New, 3), "Why?");
        notes.write("src/a.rs", (Side::New, 20), " Name it.\nAnd test it. ");
        notes.write("src/a.rs", (Side::Old, 9), "Keep this.");
        notes.write("src/a.rs", (Side::New, 9), "gone");
        notes.write("src/a.rs", (Side::New, 9), "  ");
        let expected = "src/a.rs:9 (removed)  Keep this.\n\
                        src/a.rs:20  Name it.\n  And test it.\n\
                        src/b.rs:3  Why?";
        assert_eq!(notes.reason(), expected);
        assert_eq!((notes.len(), notes.count_in("src/a.rs")), (3, 2));
        assert_eq!(notes.on("src/b.rs", (Side::New, 3)), Some("Why?"));
        assert_eq!(notes.on("src/b.rs", (Side::Old, 3)), None);
    }

    #[test]
    fn a_note_can_be_changed() {
        let mut notes = Notes::default();
        notes.write("a", (Side::New, 1), "one");
        notes.write("a", (Side::New, 1), "two");
        assert_eq!(notes.reason(), "a:1  two");
    }
}
