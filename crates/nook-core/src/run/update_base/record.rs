//! What an update can change, written down before the first change. So nook can put it back also if
//! it was killed in the middle, and a person can if nook cannot.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::iter;
use std::ops::Deref;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use nook_protocol::base::Left;
use nook_protocol::event::ProcessGroupStarted;
use nook_protocol::text::{one_line, shell_word};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::before::lock_of;
use crate::Error;
use crate::system::below::Stamp;
use crate::system::files::{file_error, read_if_exists, remove, remove_dir};
use crate::system::private;

const RECORD: &str = "record.json";
/// What is not put back yet, as a person hears of it.
const LEFT: &str = "left.json";
const LIST: &str = "put-back.txt";
const COPIES: &str = "copies";

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Record {
    /// The worktree.
    pub(super) place: Name,
    pub(super) branch: String,
    pub(super) from: String,
    pub(super) to: String,
    pub(super) files: Vec<Touched>,
    /// The directories that were there, of those with one of the files.
    pub(super) dirs: BTreeSet<Name>,
    pub(super) index: Option<Index>,
    /// Git writes it before it changes the first file.
    pub(super) orig_head: Option<String>,
    /// Of this update alone, for the files that are made beside others.
    pub(super) id: String,
    /// Git with its hooks. `None` as long as it does not run.
    pub(super) git: Option<ProcessGroupStarted>,
}

/// A file that the update adds, changes, or deletes.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Touched {
    /// Relative to the worktree.
    pub(super) path: Name,
    pub(super) was: Was,
    /// The mode and the blob in the commit that the branch moves to.
    pub(super) mode: String,
    pub(super) blob: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Was {
    Missing,
    /// The directory of a submodule, or something else of the person.
    Dir,
    Link(Name),
    /// There is a [copy](copy_of).
    File(Stamp),
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Index {
    pub(super) path: Name,
    pub(super) is_locked: bool,
}

/// A path, which need not be UTF-8.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Name(PathBuf);

impl From<&Path> for Name {
    fn from(path: &Path) -> Self {
        Self(path.to_owned())
    }
}

impl Deref for Name {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl std::borrow::Borrow<Path> for Name {
    fn borrow(&self) -> &Path {
        &self.0
    }
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Written {
    Text(String),
    Bytes(Vec<u8>),
}

impl Serialize for Name {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let written = match self.0.to_str() {
            Some(text) => Written::Text(text.to_owned()),
            None => Written::Bytes(self.0.as_os_str().as_bytes().to_vec()),
        };
        written.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Name {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self(match Written::deserialize(deserializer)? {
            Written::Text(text) => text.into(),
            Written::Bytes(bytes) => OsStr::from_bytes(&bytes).into(),
        }))
    }
}

impl Touched {
    /// Or a directory was there. So only what Git made goes.
    pub(super) fn was_missing(&self) -> bool {
        matches!(self.was, Was::Missing | Was::Dir)
    }
}

/// Numbers, because a disk can take `a` and `A` for the same file.
pub(super) fn copy_of(dir: &Path, file: usize) -> PathBuf {
    dir.join(COPIES).join(file.to_string())
}

pub(super) fn copy_of_index(dir: &Path) -> PathBuf {
    dir.join(COPIES).join("index")
}

/// Makes the directory `dir` of an update new, with a place for its copies.
pub(super) fn begin(dir: &Path) -> Result<(), Error> {
    remove_dir(dir)?;
    let copies = dir.join(COPIES);
    private::create_dir(&copies).map_err(|error| file_error(&copies, &error))
}

/// Nothing has changed, or everything is as it has to be.
pub(super) fn end(dir: &Path) {
    // First, so that a later start does not take a part of the copies for all of them.
    let ended = remove(&dir.join(RECORD)).and_then(|()| remove_dir(dir));
    if let Err(error) = ended {
        tracing::warn!(%error, "could not delete the copies of an update");
    }
}

/// As the last time that somebody tried to put it back.
pub(crate) fn left_in(dir: &Path) -> Result<Option<Left>, Error> {
    read(&dir.join(LEFT))
}

fn read<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>, Error> {
    let Some(bytes) = read_if_exists(path)? else {
        return Ok(None);
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|source| Error::failed(format!("{} is not valid", path.display()), source))
}

fn write(path: &Path, it: &impl Serialize) -> Result<(), Error> {
    let json = serde_json::to_vec(it).expect("it has only texts for keys");
    private::replace(path, &json).map_err(|error| file_error(path, &error))
}

impl Record {
    /// `None` if no update is in the middle.
    pub(super) fn read(dir: &Path) -> Result<Option<Self>, Error> {
        read(&dir.join(RECORD))
    }

    pub(super) fn write(&self, dir: &Path) -> Result<(), Error> {
        write(&dir.join(RECORD), self)
    }

    /// Before the first change, because the disk can be full later.
    pub(super) fn write_list(&self, dir: &Path) -> Result<(), Error> {
        let mut list = format!(
            "# Each command puts one file back as it was before the update of {}.\n",
            one_line(&self.branch)
        );
        let index = self.files.len();
        for (_, command) in { iter::once(index + 1).chain(0..=index) }
            .filter_map(|number| self.name_and_command(dir, number))
        {
            let _ = writeln!(list, "{command}");
        }
        let path = dir.join(LIST);
        private::replace(&path, list.as_bytes()).map_err(|error| file_error(&path, &error))
    }

    /// `number` is one of [`Record::files`]. Behind the last one comes the index, and then its
    /// lock. The command puts it back.
    fn name_and_command(&self, dir: &Path, number: usize) -> Option<(String, String)> {
        let Some(behind) = number.checked_sub(self.files.len()) else {
            let Touched { path, was, .. } = &self.files[number];
            let at = word(&self.place.join(&**path));
            let command = match was {
                Was::Missing => format!("rm {at}"),
                Was::Dir => format!("mkdir -p {at}"),
                // Not through a link that somebody has put there, and not into a directory.
                Was::Link(target) => format!("rm -f {at} && ln -s {} {at}", word(target)),
                Was::File(_) => {
                    let copy = word(&copy_of(dir, number));
                    format!("rm -f {at} && cp -p {copy} {at}")
                }
            };
            return Some((one_line(&path.to_string_lossy()), command));
        };
        let index = &*self.index.as_ref()?.path;
        let (path, command) = if behind == 0 {
            let copy = word(&copy_of_index(dir));
            (index.to_owned(), format!("cp -p {copy} {}", word(index)))
        } else {
            let lock = lock_of(index);
            let command = format!("rm -f {}", word(&lock));
            (lock, command)
        };
        Some((one_line(&path.to_string_lossy()), command))
    }

    /// The `numbers` are as in [`Record::name_and_command`]. Keeps it for [`left_in`].
    pub(super) fn leave(&self, dir: &Path, numbers: &[usize]) -> Option<Left> {
        let left = { numbers.iter() }.filter_map(|number| self.name_and_command(dir, *number));
        let (files, commands): (Vec<_>, Vec<_>) = left.unzip();
        let left = Left {
            files,
            list: dir.join(LIST).display().to_string(),
            command: commands.into_iter().next()?,
        };
        // Whoever asks for an update hears of it anyway.
        if let Err(error) = write(&dir.join(LEFT), &left) {
            tracing::warn!(%error, "could not write down what an update left");
        }
        Some(left)
    }
}

fn word(path: &Path) -> String {
    shell_word(&path.to_string_lossy())
}
