//! Whether the project is [stopped](crate::stop). It is no event, because it is about no task,
//! and only the last stop matters.

use std::path::Path;
use std::time::SystemTime;

use rusqlite::{Connection, OptionalExtension as _};
use tokio::sync::watch;

use super::{EventStore, InDatabase as _, begin};
use crate::Error;
use crate::event::{from_millis, to_millis};
use crate::stop::{Stop, StoppedBy};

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
    /// is, because a person has to see its reason.
    pub(crate) fn stop_project(
        &mut self,
        by: StoppedBy,
        reason: Option<String>,
    ) -> Result<Stop, Error> {
        let path = &self.path;
        let tx = begin(&mut self.conn).in_db(path)?;
        if let Some(stop) = read(&tx, path)?.filter(|stop| stop.by == StoppedBy::Nook) {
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
        self.conn
            .execute("DELETE FROM project_stop", [])
            .in_db(&self.path)?;
        self.recorded.send_replace(());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::event::CheckStarted;
    use crate::queue::Reschedule;
    use crate::stop::StoppedBy::{Nook, User};
    use crate::store::fixture::{Fixture, change, created};
    use crate::task::TaskId;
    use crate::task::TaskState::{
        self, Failed, NeedsReview, Passed, Preparing, Queued, Running, Verifying, Waiting,
    };

    fn in_state(state: TaskState, branch: &str) -> crate::event::TaskCreated {
        crate::event::TaskCreated {
            state,
            ..created(branch)
        }
    }

    #[test]
    fn the_last_stop_counts_but_one_by_nook_stays_until_a_person_starts_the_project() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        assert_eq!(store.stop().unwrap(), None);
        let mut stop = |by, reason: &str| {
            let stop = store.stop_project(by, Some(reason.to_owned())).unwrap();
            // Another daemon reads the same.
            assert_eq!(fixture.open().stop().unwrap().as_ref(), Some(&stop));
            (stop.by, stop.reason.unwrap())
        };
        assert_eq!(stop(User, "first"), (User, "first".to_owned()));
        assert_eq!(stop(User, "second"), (User, "second".to_owned()));
        assert_eq!(stop(Nook, "a hook"), (Nook, "a hook".to_owned()));
        assert_eq!(stop(User, "third"), (Nook, "a hook".to_owned()));
        assert_eq!(stop(Nook, "another"), (Nook, "a hook".to_owned()));

        store.start_project().unwrap();
        assert_eq!(fixture.open().stop().unwrap(), None);
    }

    /// The daemon that runs Nook itself has such a database, because the version was not raised.
    #[test]
    fn a_database_that_was_made_before_there_were_stops_gets_the_table() {
        let fixture = Fixture::new();
        let store = fixture.open();
        store
            .conn()
            .execute_batch("DROP TABLE project_stop")
            .unwrap();
        assert_eq!(fixture.open().stop().unwrap(), None);
    }

    #[test]
    fn a_stop_and_a_start_wake_who_follows_the_store() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let mut recorded = store.subscribe();
        store.stop_project(User, None).unwrap();
        assert!(recorded.has_changed().unwrap());
        recorded.borrow_and_update();
        store.start_project().unwrap();
        assert!(recorded.has_changed().unwrap());
    }

    #[test]
    fn a_stopped_project_refuses_what_starts_something_and_nothing_else() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        for (branch, state) in [
            ("1", Preparing),
            ("2", Running),
            ("3", Verifying),
            ("4", NeedsReview),
            ("5", Queued),
            ("6", Failed),
        ] {
            store.create_task(|_| in_state(state, branch)).unwrap();
        }
        store.stop_project(User, Some("a test".to_owned())).unwrap();
        // Another store of the project knows it too.
        let mut store = fixture.open();
        let id = |id| TaskId::new(id).unwrap();
        let refusal = "the project is stopped: a test; `nook project start` starts it again";

        let new = store.create_task(|_| created("7")).unwrap_err();
        assert_eq!(new.to_string(), refusal);
        for (task, from, to) in [
            (1, Preparing, Running),
            (4, NeedsReview, Verifying),
            (4, NeedsReview, Running),
            (5, Queued, Preparing),
            (6, Failed, Preparing),
        ] {
            let refused = store.change_state(id(task), change(from, to, "test"));
            assert_eq!(refused.unwrap_err().to_string(), refusal, "{from} to {to}");
            assert_eq!(store.task(id(task)).unwrap().state, from);
        }
        let gate = CheckStarted {
            name: "test".to_owned(),
            number: 1,
            total: 1,
        };
        let refused = store.record_check_started(id(3), gate.clone());
        assert_eq!(refused.unwrap_err().to_string(), refusal);

        // What ran ends, a person decides, and tasks are asked for and wait.
        for (task, from, to) in [
            (1, Preparing, TaskState::Error),
            (2, Running, Verifying),
            (3, Verifying, Passed),
            (4, NeedsReview, Passed),
            (6, Failed, Queued),
        ] {
            let moved = store.change_state(id(task), change(from, to, "test"));
            assert_eq!(moved.unwrap().state, to);
        }
        for (branch, state) in [("7", Queued), ("8", Waiting)] {
            store.create_task(|_| in_state(state, branch)).unwrap();
        }
        let after = Reschedule {
            after: vec![id(2)],
            ..Reschedule::default()
        };
        assert_eq!(store.reschedule(id(5), &after).unwrap().state, Waiting);

        store.start_project().unwrap();
        store.record_check_started(id(2), gate).unwrap();
    }
}
