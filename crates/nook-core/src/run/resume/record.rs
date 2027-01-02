//! An agent that goes on in a conversation adds to the file, so what an earlier run ended with is
//! still there.

use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use nook_agent::open_file;

/// How many bytes of the end tell a record from another one. Its lines have times and IDs in them,
/// so no two records are the same for so long.
const TOLD_BY: u64 = 1 << 16;

/// The default is the start of any record.
#[derive(Debug, Clone, Default)]
pub(crate) struct Mark {
    /// `None` for the start of any record.
    path: Option<PathBuf>,
    length: u64,
    last: Vec<u8>,
}

impl Mark {
    pub(crate) fn at_end_of(path: &Path) -> io::Result<Self> {
        let mut file = open_file(path)?.ok_or(io::ErrorKind::InvalidInput)?;
        let from = file.metadata()?.len().saturating_sub(TOLD_BY);
        let last = read_from(&mut file, from, TOLD_BY)?;
        Ok(Self {
            path: Some(path.to_owned()),
            length: from + last.len() as u64,
            last,
        })
    }

    /// At most the last `limit` bytes. `None` if nobody can tell what is new: `path` is no file or
    /// not the record of this place, or the file is shorter or another one now.
    pub(crate) fn added_to(&self, path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
        if self.path.as_deref().is_some_and(|record| record != path) {
            return Ok(None);
        }
        let Some(mut file) = open_file(path)? else {
            return Ok(None);
        };
        let known = self.last.len() as u64;
        if read_from(&mut file, self.length - known, known)? != self.last {
            return Ok(None);
        }
        let end = file.metadata()?.len().saturating_sub(limit);
        read_from(&mut file, end.max(self.length), limit).map(Some)
    }
}

fn read_from(file: &mut File, start: u64, limit: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests;
