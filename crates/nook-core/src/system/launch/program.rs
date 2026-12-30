//! The program in which the steps of a daemon [wait](super::wait).
//!
//! It has to be the `nook` of the daemon itself. An update, a rollback, or Homebrew can put another
//! one in its place while tasks run, or delete it, and an older one does not know how to wait.

use std::fs::{self, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::system::paths::NookDir;

/// The program that runs now. Fails if it is not known where it is, or it is gone.
#[cfg(not(test))]
pub(crate) fn running() -> io::Result<PathBuf> {
    if cfg!(target_os = "linux") {
        // This leads to the file of the running program, also once its path leads to another one.
        return Ok(Path::new("/proc/self/exe").to_owned());
    }
    // The path can be a link.
    fs::canonicalize(std::env::current_exe()?)
}

/// The unit tests run in a program that cannot wait.
#[cfg(test)]
#[expect(clippy::unnecessary_wraps, reason = "as above")]
pub(crate) fn running() -> io::Result<PathBuf> {
    Ok(nook_test_support::waiter())
}

/// The program in which steps wait.
#[derive(Debug)]
pub(crate) struct Program {
    path: PathBuf,
    /// Where it is too once another file is at `path`.
    kept: Option<Kept>,
}

/// The copy of a program.
#[derive(Debug)]
struct Kept {
    path: PathBuf,
    /// The file that was copied, as it was then.
    file: Seen,
}

/// The device and the number of a file.
type FileId = (u64, u64);

/// What tells whether a file is still the one that was seen, with the same content. A program that
/// writes into it keeps its [`FileId`], as `cp` does, and can also set back when it was modified. When
/// it was changed is for the system to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    id: FileId,
    size: u64,
    /// In seconds and nanoseconds, as the next one.
    modified: (i64, i64),
    changed: (i64, i64),
}

/// How often the program is copied if something about its file changes each time.
const COPIES: usize = 5;

impl Seen {
    /// The file at `path`, or the one that the link there leads to.
    fn at(path: &Path) -> io::Result<Self> {
        let file = fs::metadata(path)?;
        Ok(Self {
            id: id_of(&file),
            size: file.size(),
            modified: (file.mtime(), file.mtime_nsec()),
            changed: (file.ctime(), file.ctime_nsec()),
        })
    }

    /// Whether nothing tells that `now` has other content than this. The system also sets when a file
    /// was changed if it only gets another name or an attribute, such as by a backup.
    fn may_be_as_before(self, now: Self) -> bool {
        let changed = self.changed;
        self == Self { changed, ..now }
    }
}

impl Program {
    /// The program at `path`, whatever is there.
    pub(crate) fn at(path: PathBuf) -> Self {
        Self { path, kept: None }
    }

    /// Where the program is now. The copy is used only if it has to be, because macOS checks a new
    /// file for a while when it first starts from it. It is also used while another program is still
    /// being written into the file.
    pub(crate) fn path(&self) -> &Path {
        let is_replaced = |kept: &&Kept| Seen::at(&self.path).map_or(true, |now| now != kept.file);
        let kept = self.kept.as_ref().filter(is_replaced);
        kept.map_or(&self.path, |kept| &kept.path)
    }
}

fn id_of(file: &Metadata) -> FileId {
    (file.dev(), file.ino())
}

/// Like [`running`], for the daemon of `nook`, which holds the single-instance lock. What this
/// returns leads to the program for as long as the daemon runs. The daemon has to call this
/// as soon as it has the lock, because another `nook` can take the place of its own at any time.
///
/// # Errors
///
/// Fails if the program is not there anymore, or if another one was put in its place right now. No step
/// could start then, so the daemon must not. The next command starts one from the `nook` that is
/// there by then.
pub(crate) fn of_daemon(nook: &NookDir) -> Result<Program, Error> {
    let program = found(running())?;
    if cfg!(target_os = "linux") {
        return Ok(Program::at(program));
    }
    keep(program, nook.daemon_program(), copy)
}

/// The program that was `looked` for, or what the daemon says if it is not there.
fn found(looked: io::Result<PathBuf>) -> Result<PathBuf, Error> {
    let what = "could not find the nook of this daemon, which starts the steps of the tasks; was it \
                replaced or removed just now? Run the command again";
    looked.map_err(|error| Error::failed(what, error))
}

/// Makes the file at the second path a copy of the first one.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    fs::copy(from, to).map(drop)
}

/// Keeps what `copy` makes of `program` as `kept`, in place of what an earlier daemon kept there. If
/// this is not possible, the program is only where it is.
///
/// # Errors
///
/// Fails if the program became another one meanwhile.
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

/// Makes `kept` what `copy` makes of `program`, and returns which file the program is, or `None` if it
/// became another one meanwhile. Then the copy can have a part of each. What is there stays
/// until the new one is complete, because it can be the last copy of nook, and the one that runs now.
///
/// It is no hard link. Whenever a name of a file goes, macOS can kill a program that starts from another
/// name of it at that moment, see `docs/platform-behavior.md`, section 22.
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
    // Only the daemon that holds the lock writes here, but an earlier one can have been killed.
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
                // A part of a copy only takes space.
                let _ = fs::remove_file(&new);
            }
            if is_still_own {
                copied?;
                break;
            }
            let Some(now) = now.filter(|now| tries < COPIES && own.may_be_as_before(*now)) else {
                return Ok(None);
            };
            // Something may have been written all the same, so this copy does not count.
            own = now;
            tries += 1;
        }
    }
    fs::rename(&new, kept)?;
    Ok(Some(own))
}

#[cfg(test)]
mod tests;
