//! A patch of Git as files, hunks, and lines.

use std::ops::Range;

use nook_protocol::commits::{FILE_HEADER, name_in_header};

use crate::clean::{code, one_line};

mod words;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Patch {
    pub files: Vec<FileDiff>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    /// As the daemon knows it, so not cleaned. [`FileDiff::name`] is for the screen.
    pub path: String,
    /// If it had another one.
    pub old_path: Option<String>,
    pub change: Change,
    /// The mode before and after, such as `100644` and `100755`, if it changed.
    pub modes: Option<(String, String)>,
    /// Nobody can read its changes, so it has no hunks.
    pub is_binary: bool,
    pub hunks: Vec<Hunk>,
    pub added: usize,
    pub removed: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Added,
    Deleted,
    Modified,
    Renamed,
    Copied,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// Of the first line, from 1.
    pub old_start: u32,
    pub new_start: u32,
    /// What Git says about where it is, such as the function. Cleaned.
    pub heading: String,
    pub lines: Vec<Line>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    /// `None` for an added one.
    pub old: Option<u32>,
    /// `None` for a removed one.
    pub new: Option<u32>,
    /// Cleaned, without the sign and the line break.
    pub text: String,
    /// The bytes of `text` that changed, if the line has a counterpart.
    pub marks: Vec<Range<usize>>,
    /// The file ends here without a line break.
    pub lacks_newline: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

impl FileDiff {
    /// For the screen.
    #[must_use]
    pub fn name(&self) -> String {
        match &self.old_path {
            Some(old) => format!("{} → {}", one_line(old), one_line(&self.path)),
            None => one_line(&self.path),
        }
    }

    /// Where the line `new` of the changed file is, as the hunk and the line in it.
    #[must_use]
    pub fn find(&self, new: u32) -> Option<(usize, usize)> {
        self.hunks.iter().enumerate().find_map(|(at, hunk)| {
            let line = hunk.lines.iter().position(|line| line.new == Some(new))?;
            Some((at, line))
        })
    }

    fn of_header(names: &[u8]) -> Self {
        let name = name_in_header(names);
        let is_quoted = names.starts_with(b"\"");
        let name = if is_quoted {
            unescaped(name)
        } else {
            name.to_vec()
        };
        Self {
            path: String::from_utf8_lossy(&name).into_owned(),
            old_path: None,
            change: Change::Modified,
            modes: None,
            is_binary: false,
            hunks: Vec::new(),
            added: 0,
            removed: 0,
        }
    }

    fn take_header(&mut self, line: &[u8]) {
        let after = |prefix: &str| line.strip_prefix(prefix.as_bytes());
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        if after("new file mode ").is_some() {
            self.change = Change::Added;
        } else if after("deleted file mode ").is_some() {
            self.change = Change::Deleted;
        } else if let Some(mode) = after("old mode ") {
            self.modes = Some((text(mode), String::new()));
        } else if let Some(mode) = after("new mode ") {
            if let Some((_, new)) = &mut self.modes {
                *new = text(mode);
            }
        } else if let Some(name) = after("rename from ").or_else(|| after("copy from ")) {
            self.old_path = Some(path(name));
        } else if let Some(name) = after("rename to ") {
            (self.change, self.path) = (Change::Renamed, path(name));
        } else if let Some(name) = after("copy to ") {
            (self.change, self.path) = (Change::Copied, path(name));
        } else if line == b"GIT binary patch" || line.starts_with(b"Binary files ") {
            self.is_binary = true;
        }
    }
}

/// How many lines of a hunk are still to come, and the numbers of the next ones.
#[derive(Default)]
struct Left {
    old: u32,
    new: u32,
    next_old: u32,
    next_new: u32,
}

impl Patch {
    /// What is before the first file, such as the counts of a commit, is left out. A part that is
    /// no patch never fails the rest.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Self {
        let mut files: Vec<FileDiff> = Vec::new();
        let mut left = Left::default();
        for line in bytes.split_inclusive(|&byte| byte == b'\n') {
            let line = line.strip_suffix(b"\n").unwrap_or(line);
            // A line of a hunk can look like a header, so they are counted.
            if (left.old, left.new) != (0, 0)
                && let Some(file) = files.last_mut()
                && file.take_line(line, &mut left)
            {
                continue;
            }
            left = Left::default();
            if let Some(names) = line.strip_prefix(FILE_HEADER) {
                files.push(FileDiff::of_header(names));
                continue;
            }
            let Some(file) = files.last_mut() else {
                continue;
            };
            if let Some((hunk, lines)) = Hunk::of_header(line) {
                file.hunks.push(hunk);
                left = lines;
            } else if line.starts_with(b"\\") {
                file.lacks_newline();
            } else if file.hunks.is_empty() {
                file.take_header(line);
            }
        }
        for hunk in files.iter_mut().flat_map(|file| &mut file.hunks) {
            hunk.hide_common_returns();
            hunk.mark_words();
        }
        Self { files }
    }

    #[must_use]
    pub fn file(&self, path: &str) -> Option<&FileDiff> {
        self.files.iter().find(|file| file.path == path)
    }
}

impl FileDiff {
    /// Returns whether that is a line of the hunk.
    fn take_line(&mut self, line: &[u8], left: &mut Left) -> bool {
        let Some(hunk) = self.hunks.last_mut() else {
            return false;
        };
        let (kind, text) = match line.split_first() {
            Some((b' ', text)) => (LineKind::Context, text),
            Some((b'+', text)) => (LineKind::Added, text),
            Some((b'-', text)) => (LineKind::Removed, text),
            Some((b'\\', _)) => {
                self.lacks_newline();
                return true;
            }
            // Some programs leave out the space of an empty line.
            None => (LineKind::Context, line),
            Some(_) => return false,
        };
        let (has_old, has_new) = (kind != LineKind::Added, kind != LineKind::Removed);
        if has_old && left.old == 0 || has_new && left.new == 0 {
            return false;
        }
        let (old, new) = (left.next_old, left.next_new);
        for (count, next, is_here) in [
            (&mut left.old, &mut left.next_old, has_old),
            (&mut left.new, &mut left.next_new, has_new),
        ] {
            *count -= u32::from(is_here);
            *next = next.saturating_add(u32::from(is_here));
        }
        self.added += usize::from(!has_old);
        self.removed += usize::from(!has_new);
        hunk.lines.push(Line {
            kind,
            old: has_old.then_some(old),
            new: has_new.then_some(new),
            text: code(&String::from_utf8_lossy(text)),
            marks: Vec::new(),
            lacks_newline: false,
        });
        true
    }

    fn lacks_newline(&mut self) {
        let hunk = self.hunks.last_mut();
        if let Some(line) = hunk.and_then(|hunk| hunk.lines.last_mut()) {
            line.lacks_newline = true;
        }
    }
}

/// How [`code`] shows the carriage return of a file with the line breaks of Windows.
const RETURN: &str = "\\u{d}";

impl Hunk {
    /// For a line such as `@@ -1,2 +3,4 @@ fn main() {`.
    fn of_header(line: &[u8]) -> Option<(Self, Left)> {
        let line = String::from_utf8_lossy(line.strip_prefix(b"@@ -")?);
        let (ranges, heading) = line.split_once(" @@")?;
        let (old, new) = ranges.split_once(" +")?;
        let range = |text: &str| -> Option<(u32, u32)> {
            match text.split_once(',') {
                Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
                None => Some((text.parse().ok()?, 1)),
            }
        };
        let ((old_start, old), (new_start, new)) = (range(old)?, range(new)?);
        let hunk = Self {
            old_start,
            new_start,
            heading: code(heading.trim()),
            lines: Vec::with_capacity(old.max(new).min(10_000) as usize),
        };
        let left = Left {
            old,
            new,
            next_old: old_start,
            next_new: new_start,
        };
        Some((hunk, left))
    }

    /// If all lines end with one, it says nothing.
    fn hide_common_returns(&mut self) {
        if self.lines.iter().all(|line| line.text.ends_with(RETURN)) {
            for line in &mut self.lines {
                line.text.truncate(line.text.len() - RETURN.len());
            }
        }
    }

    /// Each block of removed lines with the added ones right after it.
    fn mark_words(&mut self) {
        let mut at = 0;
        while at < self.lines.len() {
            let run = |from: usize, kind| {
                let rest = self.lines[from..].iter();
                from + rest.take_while(|line| line.kind == kind).count()
            };
            let added = run(at, LineKind::Removed);
            let end = run(added, LineKind::Added);
            if at < added && added < end {
                let (before, after) = self.lines[at..end].split_at_mut(added - at);
                words::mark(before, after);
            }
            at = end.max(at + 1);
        }
    }
}

/// Git puts a name with special characters in quotes.
fn path(name: &[u8]) -> String {
    let inside = name
        .strip_prefix(b"\"")
        .and_then(|it| it.strip_suffix(b"\""));
    let name = inside.map_or_else(|| name.to_vec(), unescaped);
    String::from_utf8_lossy(&name).into_owned()
}

/// As in C: `\t`, `\"`, `\\`, and three octal digits for a byte.
fn unescaped(name: &[u8]) -> Vec<u8> {
    let mut plain = Vec::with_capacity(name.len());
    let mut rest = name;
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        if byte != b'\\' {
            plain.push(byte);
            continue;
        }
        let octal = rest.get(..3).and_then(|digits| {
            let digits = std::str::from_utf8(digits).ok()?;
            u8::from_str_radix(digits, 8).ok()
        });
        if let Some(byte) = octal {
            plain.push(byte);
            rest = &rest[3..];
        } else if let Some((&escaped, after)) = rest.split_first() {
            rest = after;
            plain.push(match escaped {
                b'a' => 7,
                b'b' => 8,
                b't' => b'\t',
                b'n' => b'\n',
                b'v' => 11,
                b'f' => 12,
                b'r' => b'\r',
                other => other,
            });
        }
    }
    plain
}

#[cfg(test)]
mod tests;
