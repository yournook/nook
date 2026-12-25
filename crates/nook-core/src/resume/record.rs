//! The file in which an agent keeps a conversation. An agent that goes on in one adds to the
//! file, so what an earlier run ended with is still there.

use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::OFlags;

/// How much of the end of a record tells it from another one. Its lines have times and IDs in
/// them, so no two records are the same for so long.
const TOLD_BY: u64 = 1 << 16;

/// Where a record ended at some time. The default is the start of any record.
#[derive(Debug, Clone, Default)]
pub(crate) struct Mark {
    /// The record, or `None` if this is the start of any.
    path: Option<PathBuf>,
    length: u64,
    /// What was right before that place.
    last: Vec<u8>,
}

impl Mark {
    /// Where the record at `path` ends now.
    ///
    /// # Errors
    ///
    /// Fails if `path` cannot be read or is no file.
    pub(crate) fn at_end_of(path: &Path) -> io::Result<Self> {
        let mut file = open(path)?.ok_or(io::ErrorKind::InvalidInput)?;
        let from = file.metadata()?.len().saturating_sub(TOLD_BY);
        let last = read_from(&mut file, from, TOLD_BY)?;
        Ok(Self {
            path: Some(path.to_owned()),
            length: from + last.len() as u64,
            last,
        })
    }

    /// The last `limit` bytes of what the record at `path` has after this place. `None` if nobody
    /// can tell what is new in it: it is no file or not the record of this place, or what was
    /// before this place is not there anymore, because the file is shorter or another one now.
    ///
    /// # Errors
    ///
    /// Fails if `path` cannot be read.
    pub(crate) fn added_to(&self, path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
        if self.path.as_deref().is_some_and(|record| record != path) {
            return Ok(None);
        }
        let Some(mut file) = open(path)? else {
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

/// Opens the record at `path`, or gives `None` if that is no file. The agent chose the path, and
/// opening a pipe would wait for a writer.
pub(crate) fn open(path: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(OFlags::NONBLOCK.bits().cast_signed())
        .open(path)?;
    let is_file = file.metadata()?.is_file();
    Ok(is_file.then_some(file))
}

/// At most `limit` bytes of `file` from the byte `start` on.
fn read_from(file: &mut File, start: u64, limit: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use nook_test_support::TempHome;

    use super::{Mark, TOLD_BY};

    /// What counts as added if the record was `before` at the mark and is `after` now, in
    /// another file with the same name.
    fn added(before: &str, after: &str, limit: u64) -> Option<String> {
        let home = TempHome::new();
        let [record, new] = ["record.jsonl", "new"].map(|name| home.path().join(name));
        fs::write(&record, before).unwrap();
        let mark = Mark::at_end_of(&record).unwrap();
        fs::write(&new, after).unwrap();
        fs::rename(&new, &record).unwrap();
        let added = mark.added_to(&record, limit).unwrap();
        added.map(|added| String::from_utf8(added).unwrap())
    }

    #[test]
    fn only_what_comes_after_the_mark_was_added() {
        // The mark keeps only the end of a long one.
        let long = "x".repeat(usize::try_from(TOLD_BY).unwrap()) + "old\n";
        for before in ["", "old\n", "cut off", &long] {
            let is = |more: &str, limit| added(before, &format!("{before}{more}"), limit);
            assert_eq!(is("", 100).as_deref(), Some(""));
            assert_eq!(is("new\n", 100).as_deref(), Some("new\n"));
            assert_eq!(is("new\n", 3).as_deref(), Some("ew\n"));
        }
    }

    #[test]
    fn nothing_counts_as_added_to_a_record_that_lost_what_it_had() {
        for after in ["", "one\n", "one\ntw", "one\ntoo\nnew\n", "two\none\ntwo\n"] {
            assert_eq!(added("one\ntwo\n", after, 100), None, "{after:?}");
        }
    }

    #[test]
    fn nothing_counts_as_added_to_another_record() {
        let home = TempHome::new();
        let [record, copy] = ["record.jsonl", "copy.jsonl"].map(|name| home.path().join(name));
        fs::write(&record, "old\n").unwrap();
        fs::write(&copy, "old\nnew\n").unwrap();
        let mark = Mark::at_end_of(&record).unwrap();
        assert_eq!(mark.added_to(&copy, 100).unwrap(), None);
    }

    #[test]
    fn the_whole_record_of_a_new_conversation_was_added() {
        let home = TempHome::new();
        let record = home.path().join("record.jsonl");
        assert!(Mark::default().added_to(&record, 100).is_err());
        fs::write(&record, "new\n").unwrap();
        let added = Mark::default().added_to(&record, 100).unwrap();
        assert_eq!(added.as_deref(), Some(&b"new\n"[..]));
    }

    #[test]
    fn a_directory_is_no_record() {
        let home = TempHome::new();
        assert!(Mark::at_end_of(home.path()).is_err());
        let added = Mark::default().added_to(home.path(), 100).unwrap();
        assert_eq!(added, None);
    }
}
