//! Converts the database of an older release, so that an update keeps the tasks.
//!
//! Only the daemon does this, when it opens the database of a project: it holds the lock that an
//! older daemon would need. All steps and the new version are one transaction, so the database is
//! either as it was or converted, whatever happens meanwhile. First, the whole database is copied,
//! because an older nook cannot read the new one, see `nook self rollback`. The copy stays until the
//! next conversion.
//!
//! No step changes an event. What reads one knows each form that it has had: a field that came
//! later has a default, and a name that changed has the one from before as an alias.

use std::error::Error as StdError;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nook_protocol::room::size::show;
use rusqlite::{Connection, ErrorCode, OpenFlags, Transaction, TransactionBehavior};

use super::{BUSY_TIMEOUT, InDatabase as _, VERSION};
use crate::Error;

/// What nook 0.1.0 wrote. Nothing was released before.
pub(super) const FIRST: u32 = 60;

/// Changes the tables from one version to the next, with `SQLite` only. A new table needs an
/// `INTEGER PRIMARY KEY`, because `SQLite` numbers the rows of any other one anew in a copy.
pub(super) type Step = fn(&Transaction<'_>) -> rusqlite::Result<()>;

/// The first one begins at [`FIRST`]. Without one for each version since then, this does not compile.
pub(super) const STEPS: &[Step] = {
    const EACH: [Step; (VERSION - FIRST) as usize] = [];
    &EACH
};

type Converted<T> = Result<T, Box<dyn StdError + Send + Sync>>;

/// The steps that are left for a database of an older version. `None` if it needs none, or if
/// `steps` begin later than it.
fn left<'a>(conn: &Connection, steps: &'a [Step]) -> rusqlite::Result<Option<&'a [Step]>> {
    let version: u32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let left = VERSION.checked_sub(version).filter(|&left| left > 0);
    let first = left.and_then(|left| steps.len().checked_sub(left as usize));
    Ok(first.map(|first| &steps[first..]))
}

pub(super) fn is_older(conn: &Connection, path: &Path, steps: &[Step]) -> Result<bool, Error> {
    Ok(left(conn, steps).in_db(path)?.is_some())
}

/// This process must have no connection to the database at `path`.
pub(super) fn convert(path: &Path, steps: &[Step]) -> Result<(), Error> {
    let size = size(path);
    convert_in(path, steps).map_err(|source| {
        let needs = if is_disk_full(&*source) {
            // For the copy, and for the log of the transaction, which can hold all of it again.
            format!(
                "; the disk is full, and this needs up to {} there",
                show(size.saturating_mul(2))
            )
        } else {
            String::new()
        };
        Error::EventStore {
            what: format!(
                "could not convert the database {} of an older version of nook, so it stays as it \
                 was{needs}",
                path.display()
            ),
            source,
        }
    })
}

fn convert_in(path: &Path, steps: &[Step]) -> Converted<()> {
    let mut conn = open_alone(path, BUSY_TIMEOUT)?;
    let Some(left) = left(&conn, steps)? else {
        return Ok(());
    };
    copy(&conn, path)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    for step in left {
        step(&tx)?;
    }
    tx.pragma_update(None, "user_version", VERSION)?;
    tx.commit()?;
    tracing::info!(
        database = %path.display(),
        version = VERSION,
        "converted the database of an older version"
    );
    Ok(())
}

/// Nobody else can read or write the database until the connection is closed. This is for programs
/// that the lock of the daemon does not keep out, such as `sqlite3`: otherwise one could write
/// something that the copy does not have.
fn open_alone(path: &Path, patience: Duration) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::default() - OpenFlags::SQLITE_OPEN_CREATE;
    let conn = Connection::open_with_flags(path, flags)?;
    conn.busy_timeout(patience)?;
    conn.pragma_update(None, "synchronous", "full")?;
    // A connection in this mode keeps the lock that its first transaction gets.
    conn.pragma_update(None, "locking_mode", "exclusive")?;
    conn.execute_batch("BEGIN EXCLUSIVE; COMMIT")?;
    Ok(conn)
}

/// The copy gets its name once all of it is on the disk.
fn copy(conn: &Connection, path: &Path) -> Converted<()> {
    let copy = copy_of(path);
    let part = copy.with_extension("db.part");
    // From a conversion that was killed.
    remove(&part)?;
    let written = write_copy(conn, &part, &copy);
    if written.is_err() {
        let _ = remove(&part);
    }
    written
}

fn write_copy(conn: &Connection, part: &Path, copy: &Path) -> Converted<()> {
    let name = part.to_str().ok_or("the path is not UTF-8")?;
    // SQLite would make a file that others can read.
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(part)?;
    conn.execute("VACUUM INTO ?1", [name])?;
    File::open(part)?.sync_all()?;
    fs::rename(part, copy)?;
    if let Some(dir) = copy.parent() {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// With what is not yet in the file itself.
fn size(database: &Path) -> u64 {
    let log = database.with_extension("db-wal");
    let sizes = [database, &log].map(|file| fs::metadata(file).map_or(0, |file| file.len()));
    sizes.iter().sum()
}

fn remove(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn is_disk_full(error: &(dyn StdError + Send + Sync + 'static)) -> bool {
    let error: &(dyn StdError + 'static) = error;
    let of_sqlite = error
        .downcast_ref()
        .and_then(rusqlite::Error::sqlite_error_code);
    let of_system = error.downcast_ref().map(io::Error::kind);
    of_sqlite == Some(ErrorCode::DiskFull) || of_system == Some(io::ErrorKind::StorageFull)
}

pub(super) fn copy_of(database: &Path) -> PathBuf {
    database.with_file_name("nook-before-update.db")
}

#[cfg(test)]
pub(super) mod tests;
