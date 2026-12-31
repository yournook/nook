//! The tests in the files that a task changed, in every language that Nook compares.
//!
//! Both versions of a file are read from Git, and nothing is run. The tests of Rust are
//! found by [`rust_tests`], and those of the other languages by [`nook_test_reader`].

use nook_protocol::event::DiffSummary;
use nook_test_reader::{Language, TestFile, Tests, language_of};

use crate::Error;
use crate::repository::task_git::{Blobs, TaskGit};
use crate::run::rust_tests::{self, RustFile};

/// The largest file that is read, in bytes.
const MAX_SIZE: usize = 4 << 20;

/// The changed files that can hold tests.
#[derive(Debug)]
pub(crate) struct TestFiles {
    /// Those in Rust.
    pub(crate) rust: Vec<RustFile>,
    /// Those in every other language.
    pub(crate) other: Vec<TestFile>,
}

/// What finds the tests in a file.
#[derive(Clone, Copy)]
enum Reader {
    Rust,
    Other(&'static Language),
}

impl Reader {
    /// The one for the file `path`, or `None` if it holds no tests that Nook compares.
    fn of(path: &str) -> Option<Self> {
        if rust_tests::is_rust(path) {
            return Some(Self::Rust);
        }
        language_of(path).map(Self::Other)
    }

    fn tests_in(self, source: &str) -> Result<Tests, String> {
        match self {
            Self::Rust => rust_tests::tests_in(source).map(Tests::from),
            Self::Other(language) => language.tests_in(source),
        }
    }
}

/// Reads the tests of every file with tests in `changes`, as they are in the base commit
/// and in `commit`.
///
/// # Errors
///
/// Fails if git cannot list the changed files. A file that cannot be read is not an error
/// here: its [`TestFile`] says so.
pub(crate) fn read(git: &TaskGit, changes: &DiffSummary, commit: &str) -> Result<TestFiles, Error> {
    let mut files = TestFiles {
        rust: Vec::new(),
        other: Vec::new(),
    };
    if !{ changes.files.iter() }.any(|file| Reader::of(&file.path).is_some()) {
        return Ok(files);
    }
    let output = git.git([
        "diff-tree",
        "-r",
        "-z",
        "--raw",
        "--no-abbrev",
        "--no-renames",
        &changes.base_commit,
        commit,
    ]);
    let output = output.text()?;
    let mut blobs = git.blobs();
    let mut fields = output.split_terminator('\0');
    while let (Some(entry), Some(path)) = (fields.next(), fields.next()) {
        let Some(reader) = Reader::of(path) else {
            continue;
        };
        let entry: Vec<&str> = entry.trim_start_matches(':').split(' ').collect();
        let &[old_mode, new_mode, old_id, new_id, _] = entry.as_slice() else {
            return Err(Error::git("diff-tree", "unexpected output"));
        };
        let file = TestFile {
            path: path.to_owned(),
            before: tests_of(&mut blobs, reader, old_mode, old_id),
            after: tests_of(&mut blobs, reader, new_mode, new_id),
        };
        match reader {
            Reader::Rust => files.rust.push(file),
            Reader::Other(_) => files.other.push(file),
        }
    }
    Ok(files)
}

fn tests_of(blobs: &mut Blobs<'_>, reader: Reader, mode: &str, id: &str) -> Result<Tests, String> {
    // Anything else is no file, a link, or another repository.
    if !mode.starts_with("100") {
        return Ok(Tests::default());
    }
    let content = blobs
        .read(id, MAX_SIZE)
        .map_err(|error| format!("it could not be read: {error}"))?
        .ok_or_else(|| format!("it is larger than {} MiB", MAX_SIZE >> 20))?;
    let source = str::from_utf8(&content).map_err(|_| "it is not UTF-8".to_owned())?;
    reader.tests_in(source)
}

#[cfg(test)]
mod tests;
