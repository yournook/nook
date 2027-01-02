//! `~/.nook/ui.toml` itself. A person writes it with an editor while the terminal UI and the app
//! are open, which write it too.

use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use nook_protocol::paths::NookDir;
use nook_words::say;
use tempfile::NamedTempFile;

use super::{Look, Problem, UI_FILE, line_of};

const PAUSE: Duration = Duration::from_millis(500);

/// Writing takes less, and a screen that waits for it stands still.
pub(super) const LOCK_WAIT: Duration = Duration::from_secs(3);

/// Only the person who it is of.
const OWN: u32 = 0o600;

/// `None` if it is missing. A link that leads nowhere is not, because somebody made it. `name` is
/// what a person calls the file, and an error names it.
pub(super) fn text_of(path: &Path, name: &str) -> Result<Option<String>, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
            return Ok(None);
        }
        Err(error) => {
            return Err(say!("{file} cannot be read: {error}", file = name, error,));
        }
    };
    String::from_utf8(bytes).map(Some).map_err(|error| {
        say!(
            "{file}, line {line}: {what}",
            file = name,
            line = line_of(error.as_bytes(), error.utf8_error().valid_up_to()),
            what = say!("the text is not valid UTF-8"),
        )
    })
}

#[must_use]
pub fn look(nook: &NookDir) -> Look {
    match text_of(&nook.ui_file(), UI_FILE) {
        Ok(text) => of_text(text),
        Err(why) => Look::Unreadable(Problem::of_the_file(why)),
    }
}

fn of_text(text: Option<String>) -> Look {
    text.map_or(Look::Missing, Look::Text)
}

/// Tells a change from a file that somebody is still writing.
#[derive(Debug)]
struct Watch {
    told: Look,
    last: Look,
}

impl Watch {
    /// A look counts if it is new and the one before found the same.
    fn next(&mut self, now: Look) -> Option<Look> {
        if now != self.last {
            self.last = now;
            return None;
        }
        if now == self.told {
            return None;
        }
        self.told = now.clone();
        Some(now)
    }
}

/// Tells each change after `told`, until `tell` says that nobody listens anymore.
pub fn watch(nook: &NookDir, told: Look, mut tell: impl FnMut(Look) -> bool) {
    let last = told.clone();
    let mut watch = Watch { told, last };
    loop {
        thread::sleep(PAUSE);
        if let Some(now) = watch.next(look(nook))
            && !tell(now)
        {
            return;
        }
    }
}

pub(super) fn write(
    nook: &NookDir,
    wait: Duration,
    change: impl Fn(&str) -> Result<String, String>,
) -> Result<Look, String> {
    in_place(nook, &nook.ui_file(), UI_FILE, wait, change).map(of_text)
}

/// Writes what `change` makes of the text, and returns what the file has then. Nothing is written if
/// that is the same. An error says what to do. `wait` is for somebody else who writes.
pub(super) fn in_place(
    nook: &NookDir,
    path: &Path,
    name: &str,
    wait: Duration,
    change: impl Fn(&str) -> Result<String, String>,
) -> Result<Option<String>, String> {
    let failed = |error: io::Error| say!("{file} cannot be written: {error}", file = name, error,);
    let is_busy = || {
        say!(
            "Something else is writing {file}. Try it again",
            file = name,
        )
    };
    let Some(_lock) = lock(nook, wait).map_err(failed)? else {
        return Err(is_busy());
    };
    // An editor knows nothing of the lock.
    for _ in 0..2 {
        let before = text_of(path, name)?;
        let text = before.as_deref().unwrap_or_default();
        let now = change(text)?;
        if now == text {
            return Ok(before);
        }
        let new = beside(path, &now).map_err(failed)?;
        if text_of(path, name)? == before {
            // The link stays, if it is one.
            let (new, file) = new;
            new.persist(file).map_err(|error| failed(error.error))?;
            return Ok(Some(now));
        }
    }
    Err(is_busy())
}

/// It goes with the returned file, and there is none if another program keeps it.
fn lock(nook: &NookDir, wait: Duration) -> io::Result<Option<File>> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(nook.root())?;
    let mut options = OpenOptions::new();
    let file = options.write(true).create(true).truncate(false).mode(OWN);
    let file = file.open(nook.ui_lock())?;
    let end = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(TryLockError::Error(error)) => return Err(error),
            Err(TryLockError::WouldBlock) if Instant::now() >= end => return Ok(None),
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// The new file, and the one whose place it takes.
fn beside(file: &Path, text: &str) -> io::Result<(NamedTempFile, PathBuf)> {
    let (file, mode) = match fs::canonicalize(file) {
        Ok(file) => {
            // To take its place would go around what its mode says.
            let mode = OpenOptions::new().write(true).open(&file)?;
            (file, mode.metadata()?.permissions())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            (file.to_owned(), fs::Permissions::from_mode(OWN))
        }
        Err(error) => return Err(error),
    };
    let dir = file.parent().unwrap_or(Path::new("/"));
    let mut new = NamedTempFile::new_in(dir)?;
    new.write_all(text.as_bytes())?;
    new.as_file().set_permissions(mode)?;
    new.as_file().sync_all()?;
    Ok((new, file))
}

#[cfg(test)]
mod tests;
