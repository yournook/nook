//! Keeps the stops of the project that are over and its starts, for its
//! [history](crate::project_history).
//!
//! A stop moves here from [`project_stop`](super::stop) in the transaction that ends it. So a daemon
//! that is killed at any moment neither loses one nor keeps one twice, and the stop that a project
//! has when this version starts first is kept too.
//!
//! The first stop that ends makes the table, so that a database of an earlier build gets it as well.

use std::path::Path;
use std::time::SystemTime;

use rusqlite::{Connection, Transaction, params};

use super::{EventStore, InDatabase as _, stop};
use crate::Error;
use crate::event::{from_millis, to_millis};
use crate::project_history::{MOST, ProjectEntry, ProjectHistory};

const TABLE: &str = include_str!("project_history.sql");

/// Keeps the stop that the project has, which is over now, as it is in the database. Returns whether
/// there was one. If not, it writes nothing, which a project without a database would refuse.
pub(super) fn keep_stop(tx: &Transaction<'_>, path: &Path) -> Result<bool, Error> {
    let is_stopped: bool = tx
        .query_row("SELECT EXISTS (SELECT 1 FROM project_stop)", [], |row| {
            row.get(0)
        })
        .in_db(path)?;
    if !is_stopped {
        return Ok(false);
    }
    tx.execute_batch(TABLE).in_db(path)?;
    tx.execute(
        "INSERT INTO project_history (stop, recorded_at) SELECT data, ?1 FROM project_stop",
        [to_millis(SystemTime::now())],
    )
    .in_db(path)?;
    forget_old(tx, path)?;
    Ok(true)
}

/// Keeps that the project was started now, after [`keep_stop`].
pub(super) fn keep_start(tx: &Transaction<'_>, path: &Path) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO project_history (stop, recorded_at) VALUES (NULL, ?1)",
        [to_millis(SystemTime::now())],
    )
    .in_db(path)?;
    forget_old(tx, path)
}

/// The last one always stays, so each number is used once and says how many came before.
fn forget_old(tx: &Transaction<'_>, path: &Path) -> Result<(), Error> {
    tx.execute(
        "DELETE FROM project_history WHERE seq <= (SELECT max(seq) FROM project_history) - ?1",
        params![MOST],
    )
    .in_db(path)?;
    Ok(())
}

impl EventStore {
    /// When and why the project was stopped and started, and its automatic retries.
    ///
    /// # Errors
    ///
    /// Fails if SQLite does, and if the stop that the project has now cannot be read, as
    /// everything about the project does until somebody starts it.
    pub(crate) fn project_history(&self) -> Result<ProjectHistory, Error> {
        let retries = self.folded()?.retry_stops.clone();
        // A stop that ends right now is in one of the two tables, and not in both or in none.
        let tx = self.conn.unchecked_transaction().in_db(&self.path)?;
        let (dropped, mut stops) = read(&tx, &self.path)?;
        let now = stop::read(&tx, &self.path)?;
        stops.extend(now.as_ref().map(ProjectEntry::stopped));
        Ok(ProjectHistory::of(dropped, stops, retries))
    }
}

/// What is kept, the oldest first, and how many older ones are not kept anymore.
fn read(conn: &Connection, path: &Path) -> Result<(usize, Vec<ProjectEntry>), Error> {
    let is_there: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'project_history')",
            [],
            |row| row.get(0),
        )
        .in_db(path)?;
    if !is_there {
        return Ok((0, Vec::new()));
    }
    let mut statement = conn
        // As bytes, because a text that is not UTF-8 would fail for all of them.
        .prepare("SELECT seq, CAST(stop AS BLOB), recorded_at FROM project_history ORDER BY seq")
        .in_db(path)?;
    let rows = statement
        .query_map([], |row| {
            let (seq, stop): (usize, Option<Vec<u8>>) = (row.get(0)?, row.get(1)?);
            Ok((seq, entry(stop.as_deref(), row.get(2)?)))
        })
        .in_db(path)?;
    let rows: Vec<_> = rows.collect::<Result<_, _>>().in_db(path)?;
    let dropped = rows.first().map_or(0, |(seq, _)| seq - 1);
    Ok((dropped, rows.into_iter().map(|(_, entry)| entry).collect()))
}

/// One that cannot be read spoils no other.
fn entry(stop: Option<&[u8]>, recorded_at: i64) -> ProjectEntry {
    let at = from_millis(recorded_at);
    match stop.map(serde_json::from_slice) {
        None => ProjectEntry::started(at),
        Some(Ok(stop)) => ProjectEntry::stopped(&stop),
        Some(Err(error)) => ProjectEntry::unreadable(at, &error.to_string()),
    }
}

#[cfg(test)]
mod tests;
