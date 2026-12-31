//! Whether the project is [stopped](crate::records::stop). It is no event, because it is about no
//! task, and only the last stop matters.

use std::path::Path;
use std::time::SystemTime;

use nook_protocol::event::{from_millis, to_millis};
use rusqlite::{Connection, OptionalExtension as _};
use tokio::sync::watch;

use super::{EventStore, InDatabase as _, begin};
use crate::Error;
use crate::records::stop::{Stop, StoppedBy};

/// The stop that the database has now.
pub(super) fn read(conn: &Connection, path: &Path) -> Result<Option<Stop>, Error> {
    let row = conn.query_row("SELECT data FROM project_stop", [], |row| {
        row.get::<_, String>(0)
    });
    let Some(data) = row.optional().in_db(path)? else {
        return Ok(None);
    };
    serde_json::from_str(&data).map(Some).map_err(|source| {
        let what = format!("the stop of the project in {} is not valid", path.display());
        Error::failed(what, source)
    })
}

impl EventStore {
    /// Why the project is stopped, or `None` if it is not.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails.
    pub fn stop(&self) -> Result<Option<Stop>, Error> {
        read(&self.conn, &self.path)
    }

    /// A channel like that of [`Stores::subscribe`](super::Stores::subscribe), which also tells
    /// of a stop and a start.
    pub(crate) fn subscribe(&self) -> watch::Receiver<()> {
        self.recorded.subscribe()
    }

    /// Stops the project, and returns the stop that it has then. A stop by Nook stays as it
    /// is, because a person has to see its reason, and so does one that says the same.
    pub(crate) fn stop_project(
        &mut self,
        by: StoppedBy,
        reason: Option<String>,
    ) -> Result<Stop, Error> {
        let path = &self.path;
        let tx = begin(&mut self.conn).in_db(path)?;
        if let Some(stop) = read(&tx, path)?
            && (stop.by == StoppedBy::Nook || (stop.by, &stop.reason) == (by, &reason))
        {
            return Ok(stop);
        }
        // As it is when it is read again.
        let at = from_millis(to_millis(SystemTime::now()));
        let stop = Stop { by, reason, at };
        let data = serde_json::to_string(&stop).expect("it has only texts for keys");
        tx.execute(
            "INSERT OR REPLACE INTO project_stop (id, data) VALUES (1, ?1)",
            [data],
        )
        .in_db(path)?;
        tx.commit().in_db(path)?;
        self.recorded.send_replace(());
        Ok(stop)
    }

    /// Starts the project again, if it is stopped. Only for a person who asks for it.
    pub(crate) fn start_project(&mut self) -> Result<(), Error> {
        let path = &self.path;
        let tx = begin(&mut self.conn).in_db(path)?;
        // A stop that cannot be read goes too, so this does not read it. A project without a
        // database would refuse to delete nothing.
        let is_stopped: bool = tx
            .query_row("SELECT EXISTS (SELECT 1 FROM project_stop)", [], |row| {
                row.get(0)
            })
            .in_db(path)?;
        if !is_stopped {
            return Ok(());
        }
        tx.execute("DELETE FROM project_stop", []).in_db(path)?;
        tx.commit().in_db(path)?;
        self.recorded.send_replace(());
        Ok(())
    }
}

#[cfg(test)]
mod tests;
