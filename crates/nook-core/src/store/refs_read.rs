//! What the refs and the Git settings were before the agent or the checks of each run that is
//! still on, for the [recovery](crate::recovery) after a crash. It is no event, because it names
//! every branch, also that of each earlier task, and nothing needs it once the run has ended.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension as _, params};

use super::{EventStore, InDatabase as _};
use crate::Error;
use crate::event::RefsRead;
use crate::task::TaskId;

/// Removes what the run of the task `id` read, if it is there.
pub(super) fn forget(conn: &Connection, path: &Path, id: TaskId) -> Result<(), Error> {
    conn.execute("DELETE FROM refs_read WHERE task_id = ?1", [id])
        .in_db(path)?;
    Ok(())
}

impl EventStore {
    /// Keeps what the current run of the task `id` read, instead of what it read before, until
    /// the task is not active anymore.
    pub(crate) fn keep_refs_read(&mut self, id: TaskId, read: &RefsRead) -> Result<(), Error> {
        let data = serde_json::to_string(read).expect("it has only texts for keys");
        self.conn
            .execute(
                "INSERT OR REPLACE INTO refs_read (task_id, data) VALUES (?1, ?2)",
                params![id, data],
            )
            .in_db(&self.path)?;
        Ok(())
    }

    /// What the current run of the task `id` read, or `None` if it has read nothing yet or the
    /// task is not active.
    pub(crate) fn refs_read(&self, id: TaskId) -> Result<Option<RefsRead>, Error> {
        let sql = "SELECT data FROM refs_read WHERE task_id = ?1";
        let row = self
            .conn
            .query_row(sql, [id], |row| row.get::<_, String>(0));
        let Some(data) = row.optional().in_db(&self.path)? else {
            return Ok(None);
        };
        serde_json::from_str(&data).map(Some).map_err(|source| {
            let database = self.path.display();
            let what = format!("the refs that task {id} read in {database} are not valid");
            Error::failed(what, source)
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::event::RefsRead;
    use crate::store::fixture::{Fixture, change, created, note};
    use crate::task::TaskState::{Error, Preparing, Running, Verifying};

    fn read(commit: &str) -> RefsRead {
        RefsRead {
            as_of: 1,
            refs: [("refs/heads/main".to_owned(), commit.to_owned())].into(),
            settings: [("config core.bare".to_owned(), "sha256:0ff".to_owned())].into(),
        }
    }

    #[test]
    fn the_last_refs_that_a_run_read_are_kept_until_it_ends_and_are_no_event() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let [one, other] =
            ["nook/1", "nook/2"].map(|branch| store.create_task(|_| created(branch)).unwrap().id);
        assert_eq!(store.refs_read(one).unwrap(), None);
        let last = store.last_seq().unwrap();

        store.keep_refs_read(one, &read("a")).unwrap();
        store.keep_refs_read(one, &read("b")).unwrap();
        store.keep_refs_read(other, &read("c")).unwrap();

        assert_eq!(store.last_seq().unwrap(), last);
        for (from, to) in [(Preparing, Running), (Running, Verifying)] {
            store.change_state(one, change(from, to, "moved")).unwrap();
            store.record_note(one, note("it goes on")).unwrap();
            // The daemon that starts after a crash opens the database again.
            assert_eq!(fixture.open().refs_read(one).unwrap(), Some(read("b")));
        }

        let ends = change(Verifying, Error, "it crashed");
        store.change_state(one, ends).unwrap();

        assert_eq!(store.refs_read(one).unwrap(), None);
        assert_eq!(store.refs_read(other).unwrap(), Some(read("c")));
    }

    /// The version was not raised for the table.
    #[test]
    fn a_database_that_was_made_before_the_table_gets_it() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        store.conn().execute_batch("DROP TABLE refs_read").unwrap();

        let mut store = fixture.open();
        store.keep_refs_read(id, &read("a")).unwrap();

        assert_eq!(store.refs_read(id).unwrap(), Some(read("a")));
    }
}
