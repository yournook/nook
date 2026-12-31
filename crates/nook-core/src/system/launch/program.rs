//! The program in which the steps of a daemon [wait](super::wait).
//!
//! It has to be the `nook` of the daemon itself. An update, a rollback, or Homebrew can replace or
//! delete that while tasks run, and an older one does not know how to wait.

use std::fs::{self, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::system::paths::NookDir;

/// Fails if it is not known where the program that runs now is, or it is gone.
#[cfg(not(test))]
pub(crate) fn running() -> io::Result<PathBuf> {
    if cfg!(target_os = "linux") {
        // This leads to the file of the running program, also once its path leads to another one.
        return Ok(Path::new("/proc/self/exe").to_owned());
    }
    fs::canonicalize(std::env::current_exe()?)
}

/// The unit tests run in a program that cannot wait.
#[cfg(test)]
#[expect(clippy::unnecessary_wraps, reason = "as above")]
pub(crate) fn running() -> io::Result<PathBuf> {
    Ok(nook_test_support::waiter())
}

#[derive(Debug)]
pub(crate) struct Program {
    path: PathBuf,
    kept: Option<Kept>,
}

#[derive(Debug)]
struct Kept {
    path: PathBuf,
    file: Seen,
}

type FileId = (u64, u64);

/// A program that writes into a file keeps its [`FileId`], as `cp` does, and can also set back when
/// it was `modified`. Only the system says when it was `changed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    id: FileId,
    size: u64,
    /// In seconds and nanoseconds, as `changed`.
    modified: (i64, i64),
    changed: (i64, i64),
}

/// How often the program is copied if something about its file changes each time.
const COPIES: usize = 5;

impl Seen {
    fn at(path: &Path) -> io::Result<Self> {
        let file = fs::metadata(path)?;
        Ok(Self {
            id: id_of(&file),
            size: file.size(),
            modified: (file.mtime(), file.mtime_nsec()),
            changed: (file.ctime(), file.ctime_nsec()),
        })
    }

    /// `changed` does not count, because the system also sets it if a file only gets another name
    /// or an attribute, such as by a backup.
    fn may_be_as_before(self, now: Self) -> bool {
        let changed = self.changed;
        self == Self { changed, ..now }
    }
}

impl Program {
    pub(crate) fn at(path: PathBuf) -> Self {
        Self { path, kept: None }
    }

    /// The copy is used only if it has to be, because macOS checks a new file for a while when it
    /// first starts from it.
    pub(crate) fn path(&self) -> &Path {
        let is_replaced = |kept: &&Kept| Seen::at(&self.path).map_or(true, |now| now != kept.file);
        let kept = self.kept.as_ref().filter(is_replaced);
        kept.map_or(&self.path, |kept| &kept.path)
    }
}

fn id_of(file: &Metadata) -> FileId {
    (file.dev(), file.ino())
}

/// The daemon of `nook` has to call this as soon as it has the single-instance lock, because
/// another `nook` can take the place of its own at any time. The result leads to the program for as
/// long as the daemon runs.
///
/// If this fails, no step could start, so the daemon must not.
pub(crate) fn of_daemon(nook: &NookDir) -> Result<Program, Error> {
    let program = found(running())?;
    if cfg!(target_os = "linux") {
        return Ok(Program::at(program));
    }
    keep(program, nook.daemon_program(), copy)
}

fn found(looked: io::Result<PathBuf>) -> Result<PathBuf, Error> {
    let what = "could not find the nook of this daemon, which starts the steps of the tasks; was it \
                replaced or removed just now? Run the command again";
    looked.map_err(|error| Error::failed(what, error))
}

fn copy(from: &Path, to: &Path) -> io::Result<()> {
    fs::copy(from, to).map(drop)
}

/// Keeps what `copy` makes of `program` as `kept`. If this is not possible, the program is only
/// where it is.
fn keep(
    program: PathBuf,
    kept: PathBuf,
    copy: impl Fn(&Path, &Path) -> io::Result<()>,
) -> Result<Program, Error> {
    let put = put(&program, &kept, copy).inspect_err(|error| {
        tracing::warn!(
            %error,
            "could not keep the program of this daemon; if nook is replaced while tasks run, \
             their next steps can fail"
        );
    });
    let kept = match put {
        Ok(Some(file)) => Some(Kept { path: kept, file }),
        Ok(None) => {
            return Err(Error::other(
                "the nook of this daemon, which starts the steps of the tasks, was replaced just now. \
                 Run the command again",
            ));
        }
        Err(_) => None,
    };
    Ok(Program {
        path: program,
        kept,
    })
}

/// `None` if the program became another file meanwhile, because the copy can have a part of each.
/// What is at `kept` stays until the new one is complete, because it can be the last copy of nook.
///
/// The copy is no hard link: whenever a name of a file goes, macOS can kill a program that starts
/// from another name of it at that moment, see `docs/platform-behavior.md`, section 22.
fn put(
    program: &Path,
    kept: &Path,
    copy: impl Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<Option<Seen>> {
    let mut own = Seen::at(program)?;
    // A link is another file, also if it leads to the program.
    let is_own =
        |path: &Path| fs::symlink_metadata(path).is_ok_and(|there| id_of(&there) == own.id);
    if is_own(kept) {
        return Ok(Some(own));
    }
    // An earlier daemon can have been killed while it wrote this file.
    let new = kept.with_extension("new");
    if !is_own(&new) {
        match fs::remove_file(&new) {
            // The copy would go into what is there, which can be the file of another program.
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut tries = 1;
        loop {
            let copied = copy(program, &new);
            let now = Seen::at(program).ok();
            let is_still_own = now == Some(own);
            if copied.is_err() || !is_still_own {
                let _ = fs::remove_file(&new);
            }
            if is_still_own {
                copied?;
                break;
            }
            let Some(now) = now.filter(|now| tries < COPIES && own.may_be_as_before(*now)) else {
                return Ok(None);
            };
            // Something may have been written, so this copy does not count.
            own = now;
            tries += 1;
        }
    }
    fs::rename(&new, kept)?;
    Ok(Some(own))
}

#[cfg(test)]
mod tests;
