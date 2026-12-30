//! Whether this nook can read the databases that are there, which one of another version may
//! have changed.

use rusqlite::{Connection, OpenFlags};

use super::connection::alone;
use super::{InDatabase as _, has_schema};
use crate::Error;
use crate::repository::project::Registry;
use crate::system::paths::NookDir;
use crate::system::paths::has_database;

/// Fails if this nook cannot read the database of a project. Changes none of them.
///
/// # Errors
///
/// Fails if another version of nook made a database, and if one or the registry cannot be read.
pub fn ensure_readable(nook: &NookDir) -> Result<(), Error> {
    for project in Registry::load(nook)?.projects() {
        if !has_database(nook, &project.name)? {
            continue;
        }
        let path = nook.database(&project.name);
        alone(&path, || {
            let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY);
            has_schema(&conn.in_db(&path)?, &path)
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
