use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rusqlite::{Connection, OpenFlags};

use super::connection::alone;
use super::convert::{self, STEPS, Step};
use super::{InDatabase as _, VERSION, has_schema};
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

/// A database that has the own version, which an older nook may not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Newer {
    /// The directory of the project, which has the database.
    pub dir: PathBuf,
    /// When the copy from before the conversion was made. `None` if there is no copy: the database
    /// may be newer than the update, or somebody deleted the copy.
    pub copied: Option<SystemTime>,
}

/// Leaves out a database that this nook has not converted yet, also if it has a copy from an earlier
/// update: who goes back to that loses more than necessary.
pub fn newer(nook: &NookDir) -> Result<Vec<Newer>, Error> {
    let mut newer = Vec::new();
    for database in databases(nook)? {
        if look(&database, |conn| has_schema(conn, &database)).is_err() {
            continue;
        }
        let copy = convert::copy_of(&database);
        let copied = if is_there(&copy)? {
            let made = fs::metadata(&copy).and_then(|file| file.modified());
            Some(made.map_err(|source| Error::EventStore {
                what: format!("could not read {}", copy.display()),
                source: source.into(),
            })?)
        } else {
            None
        };
        newer.push(Newer {
            dir: database.parent().unwrap_or(&database).to_owned(),
            copied,
        });
    }
    Ok(newer)
}

/// Whether an older nook refused a database with `error` because it has the own version, and not
/// because it is damaged, for example. Every release since 0.1.0 says it with these words.
#[must_use]
pub fn is_too_new(error: &str) -> bool {
    error.contains(&too_new(VERSION))
}

pub(super) fn too_new(version: u32) -> String {
    format!("has schema version {version}, but this nook supports up to ")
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
