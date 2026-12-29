//! The changes of the lead that Nook has taken out of the copy.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::error::describe;
use crate::private;
use crate::project::ProjectName;
use crate::task_git::file_error;

/// The directory with everything that was in the copy.
pub(super) const FILES: &str = "files";

/// The file that says what changed.
pub(super) const RECORD: &str = "change.json";

/// Something that the lead changed. It is kept, and is not in the copy anymore.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Change {
    /// Its number in the conversation, from 1 on.
    #[serde(skip)]
    pub(crate) number: u32,
    /// The project whose copy it was in, or `None` if it was beside the copies or nobody can tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) project: Option<ProjectName>,
    /// What changed, relative to the copy, or to the directory with the copies, and sorted. A
    /// directory of which the repository has nothing is one path with a `/` at its end, and the Git
    /// directory is `.git`. A path can have control characters in it.
    pub(crate) paths: Vec<String>,
    /// Why nobody can tell what changed. There are no paths then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) not_compared: Option<String>,
    /// The repositories in `files`, relative to that and sorted, by the names that
    /// [keep Git from finding them](super::hidden).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) repositories: Vec<String>,
    /// What could not be moved as usual, looked at, or hidden from Git, each a sentence. It is kept
    /// all the same.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) problems: Vec<String>,
    /// The directory with everything that was in the copy, also what did not change. Something
    /// that was deleted is not there.
    #[serde(skip)]
    pub(crate) files: PathBuf,
}

impl Change {
    /// Writes down in the directory `dir` of the change what it is.
    pub(super) fn write(&self, dir: &Path) -> Result<(), Error> {
        let file = dir.join(RECORD);
        let text = serde_json::to_vec(self).expect("paths and texts are valid JSON");
        private::replace(&file, &text).map_err(|error| file_error(&file, &error))
    }

    /// The change in `changes` with this `number`. One whose record cannot be read is still one.
    fn read(changes: &Path, number: u32) -> Self {
        let dir = changes.join(number.to_string());
        let file = dir.join(RECORD);
        let read = fs::read(&file).and_then(|text| Ok(serde_json::from_slice(&text)?));
        let read = read.unwrap_or_else(|error: io::Error| Self {
            number,
            project: None,
            paths: Vec::new(),
            not_compared: Some(describe(&file_error(&file, &error))),
            repositories: Vec::new(),
            problems: Vec::new(),
            files: PathBuf::new(),
        });
        Self {
            number,
            files: dir.join(FILES),
            ..read
        }
    }
}

/// The changes in the directory `changes` of a conversation, the first one first.
///
/// # Errors
///
/// Fails if the directory is there and cannot be read.
pub(super) fn all(changes: &Path) -> Result<Vec<Change>, Error> {
    let kept = numbers(changes)?.into_iter();
    Ok(kept.map(|number| Change::read(changes, number)).collect())
}

/// The number of the next change in the directory `changes`.
pub(super) fn next_number(changes: &Path) -> Result<u32, Error> {
    let last = numbers(changes)?.pop();
    Ok(last.unwrap_or(0) + 1)
}

/// The numbers that are names in `dir`, sorted. There are none if it is not there.
pub(super) fn numbers(dir: &Path) -> Result<Vec<u32>, Error> {
    let failed = |error| file_error(dir, &error);
    let entries = match fs::read_dir(dir) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.map_err(failed)?,
    };
    let mut numbers = Vec::new();
    for entry in entries {
        let name = entry.map_err(failed)?.file_name();
        numbers.extend(name.to_str().and_then(|name| name.parse::<u32>().ok()));
    }
    numbers.sort_unstable();
    Ok(numbers)
}
