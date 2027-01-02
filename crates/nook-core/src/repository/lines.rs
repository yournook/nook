//! What a line of a file says in a commit, and where it is in another commit.

use std::io::{self, BufRead as _, BufReader};
use std::ops::Range;
use std::path::Path;

use crate::Error;
use crate::repository::git::{PATCH_OPTIONS, PATCH_SETTINGS, git};

/// A longer file, or longer changes of one, are read up to here.
const LIMIT: u64 = 67_108_864;

/// How far from its old place a line can be written again and still be the same one.
const NEAR: u32 = 20;

/// Cut after this many characters.
const LONGEST: usize = 500;

/// `None` if the file is shorter. `line` counts from 1. Fails if the commit does not have the file.
pub(crate) fn read(
    repo: &Path,
    commit: &str,
    path: &str,
    line: u32,
) -> Result<Option<String>, Error> {
    let file = git(repo, ["cat-file", "blob", &format!("{commit}:{path}")]).stream(LIMIT, "")?;
    let Some(before) = line.checked_sub(1) else {
        return Ok(None);
    };
    let mut lines = BufReader::new(file).split(b'\n');
    let found = lines.nth(before as usize).transpose();
    Ok(found.map_err(failed)?.as_deref().map(text))
}

fn failed(error: io::Error) -> Error {
    let failed = error.downcast();
    failed.unwrap_or_else(|error| Error::git("cat-file", error))
}

fn text(line: &[u8]) -> String {
    let line = String::from_utf8_lossy(line);
    line.trim_end().chars().take(LONGEST).collect()
}

/// Where the lines of a file went between two commits.
#[derive(Debug)]
pub(crate) struct Moves {
    hunks: Vec<Hunk>,
    added: Vec<(u32, String)>,
    /// Git compares no lines of it.
    is_binary: bool,
}

/// Lines that the later commit does not have, and those that it has in their place.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hunk {
    old: Range<u32>,
    new: Range<u32>,
}

impl Moves {
    pub(crate) fn between(
        repo: &Path,
        before: &str,
        after: &str,
        path: &str,
    ) -> Result<Self, Error> {
        let patch = git(repo, ["--literal-pathspecs"])
            .args(PATCH_SETTINGS)
            .args(["diff-tree"])
            .args(PATCH_OPTIONS)
            .args(["--unified=0", before, after, "--", path])
            .attributes_from(before)
            .stream(LIMIT, "")?;
        Self::parse(BufReader::new(patch).split(b'\n')).map_err(failed)
    }

    fn parse(lines: impl Iterator<Item = io::Result<Vec<u8>>>) -> io::Result<Self> {
        let mut moves = Self {
            hunks: Vec::new(),
            added: Vec::new(),
            is_binary: false,
        };
        let mut next = 0;
        for line in lines {
            let line = line?;
            if let Some(hunk) = Hunk::parse(&line) {
                next = hunk.new.start;
                moves.hunks.push(hunk);
            } else if moves.hunks.is_empty() {
                moves.is_binary |= line.starts_with(b"Binary files ");
            } else if let Some(added) = line.strip_prefix(b"+") {
                moves.added.push((next, text(added)));
                next += 1;
            }
        }
        Ok(moves)
    }

    /// `None` if the later commit does not have the line.
    pub(crate) fn same(&self, line: u32) -> Option<u32> {
        if self.is_binary || self.hunks.iter().any(|hunk| hunk.old.contains(&line)) {
            return None;
        }
        Some(self.place(line))
    }

    /// The line itself, or the nearest one that was written since and says the same. An agent can
    /// have moved it a little, or indented it.
    pub(crate) fn follow(&self, line: u32, says: &str) -> Option<u32> {
        let near = || {
            let place = self.place(line);
            let says = says.trim();
            let added = self.added.iter();
            let same = added.filter(|(_, text)| !says.is_empty() && text.trim() == says);
            let same = same.map(|&(at, _)| (at.abs_diff(place), at));
            let nearest = same.min().filter(|&(far, _)| far <= NEAR);
            nearest.map(|(_, at)| at)
        };
        self.same(line).or_else(near)
    }

    /// Where the line is, or would be if it was not removed.
    fn place(&self, line: u32) -> u32 {
        let before = { self.hunks.iter() }.rfind(|hunk| hunk.old.start <= line);
        let Some(Hunk { old, new }) = before else {
            return line;
        };
        if old.contains(&line) {
            new.start + (line - old.start)
        } else {
            new.end + (line - old.end)
        }
    }
}

impl Hunk {
    /// Of `@@ -<start>,<count> +<start>,<count> @@`, where a count of 1 is left out. Without lines,
    /// the start is the line before.
    fn parse(line: &[u8]) -> Option<Self> {
        let line = String::from_utf8_lossy(line.strip_prefix(b"@@ -")?);
        let (old, rest) = line.split_once(" +")?;
        let (new, _) = rest.split_once(" @@")?;
        let range = |text: &str| {
            let (start, count) = text.split_once(',').unwrap_or((text, "1"));
            let (start, count) = (start.parse::<u32>().ok()?, count.parse::<u32>().ok()?);
            let start = start + u32::from(count == 0);
            Some(start..start + count)
        };
        Some(Self {
            old: range(old)?,
            new: range(new)?,
        })
    }
}

#[cfg(test)]
mod tests;
