use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rusqlite::{Connection, OpenFlags};

use super::connection::alone;
use super::convert::{self, STEPS, Step};
use super::{InDatabase as _, has_schema};
use crate::Error;
use crate::repository::project::Registry;
use crate::system::paths::{NookDir, has_database, is_there};

/// Whether the daemon of this nook can open each database, also by converting it. Changes none.
pub fn ensure_readable(nook: &NookDir) -> Result<(), Error> {
    ensure_readable_with(nook, STEPS)
}

fn ensure_readable_with(nook: &NookDir, steps: &[Step]) -> Result<(), Error> {
    for path in databases(nook)? {
        look(&path, |conn| {
            if !convert::is_older(conn, &path, steps)? {
                has_schema(conn, &path)?;
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// The database of a project from before it was converted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    pub path: PathBuf,
    /// When it was converted.
    pub from: SystemTime,
}

/// Leaves out those of the databases that an earlier nook has converted, and that this one has not
/// changed since: going back to them would lose more than it has to.
pub fn copies(nook: &NookDir) -> Result<Vec<Copy>, Error> {
    let mut copies = Vec::new();
    for database in databases(nook)? {
        let path = convert::copy_of(&database);
        let is_own = || look(&database, |conn| has_schema(conn, &database));
        if is_there(&path)? && is_own().is_ok() {
            let from = fs::metadata(&path).and_then(|file| file.modified());
            let from = from.map_err(|source| Error::EventStore {
                what: format!("could not read {}", path.display()),
                source: source.into(),
            })?;
            copies.push(Copy { path, from });
        }
    }
    Ok(copies)
}

fn databases(nook: &NookDir) -> Result<Vec<PathBuf>, Error> {
    let mut databases = Vec::new();
    for project in Registry::load(nook)?.projects() {
        if has_database(nook, &project.name)? {
            databases.push(nook.database(&project.name));
        }
    }
    Ok(databases)
}

fn look<T>(path: &Path, f: impl FnOnce(&Connection) -> Result<T, Error>) -> Result<T, Error> {
    alone(path, || {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY);
        f(&conn.in_db(path)?)
    })
}

#[cfg(test)]
mod tests;
