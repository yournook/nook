//! What is [kept](Kept) about each run that is still on, for the [recovery](crate::recovery)
//! after the daemon stopped: what the refs and the Git settings were before its agent or its
//! checks, how those ended, and who stopped it. It is no event, because it names every branch,
//! also that of each earlier task, and nothing needs it once the run has ended.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension as _, params};

use super::{EventStore, InDatabase as _, begin, lock};
use crate::Error;
use crate::error::describe;
use crate::event::{RefsRead, StateChanged};
use crate::recovery::kept::{Kept, StopOf};
use crate::task::TaskId;

/// Removes what is kept about the run of the task `id`, if there is something.
pub(super) fn forget(conn: &Connection, path: &Path, id: TaskId) -> Result<(), Error> {
    conn.execute("DELETE FROM refs_read WHERE task_id = ?1", [id])
        .in_db(path)?;
    Ok(())
}

fn read(conn: &Connection, path: &Path, id: TaskId) -> Result<Kept, Error> {
    let sql = "SELECT data FROM refs_read WHERE task_id = ?1";
    let row = conn.query_row(sql, [id], |row| row.get::<_, String>(0));
    let Some(data) = row.optional().in_db(path)? else {
        return Ok(Kept::default());
    };
    serde_json::from_str(&data).map_err(|source| {
        let database = path.display();
        let what = format!("what is kept about task {id} in {database} is not valid");
        Error::failed(what, source)
    })
}

impl EventStore {
    /// Keeps what the current run of the task `id` read, instead of what it read before, until
    /// the task is not active anymore.
    pub(crate) fn keep_refs_read(&mut self, id: TaskId, read: &RefsRead) -> Result<(), Error> {
        self.keep(
            |of| of == id,
            |kept| {
                kept.read = Some(read.clone());
                kept.ended = None;
            },
        )
    }

    /// Forgets what the current run of the task `id` read, because what changed since is recorded.
    /// What changes from now on is not from the task, until it reads them again.
    pub(crate) fn forget_refs_read(&mut self, id: TaskId) -> Result<(), Error> {
        self.keep(|of| of == id, |kept| kept.read = None)
    }

    /// Keeps that the agent or the checks of the task `id` `ended` so, until that is recorded for
    /// the task. An error is only logged, because it matters only if the daemon stops before that.
    pub(crate) fn keep_end(&mut self, id: TaskId, ended: &StateChanged) {
        let kept = self.keep(|of| of == id, |kept| kept.ended = Some(ended.clone()));
        if let Err(error) = kept {
            tracing::warn!(task = %id, error = describe(&error), "could not keep how a step ended");
        }
    }

    /// Keeps that `by` stops the runs of the tasks that `is_it` holds for, before anything of them
    /// is stopped. Whoever was first stays. An error is only logged: the runs are stopped all the
    /// same, and it matters only if the daemon is gone before they have ended.
    pub(crate) fn keep_stop(&mut self, by: StopOf, is_it: impl Fn(TaskId) -> bool) {
        let kept = self.keep(is_it, |kept| {
            kept.stopped.get_or_insert(by);
        });
        if let Err(error) = kept {
            let database = self.path.display();
            tracing::warn!(%database, ?by, error = describe(&error), "could not keep who stopped tasks");
        }
    }

    /// What is kept about the current run of the task `id`, which is nothing if the task is not
    /// active.
    pub(crate) fn kept(&self, id: TaskId) -> Result<Kept, Error> {
        read(&self.conn, &self.path, id)
    }

    /// Makes `change` to what is kept about each active task that `is_it` holds for. A task that
    /// has ended meanwhile is left out, so that nothing is there for its next run.
    fn keep(
        &mut self,
        is_it: impl Fn(TaskId) -> bool,
        change: impl Fn(&mut Kept),
    ) -> Result<(), Error> {
        let path = &self.path;
        let tx = begin(&mut self.conn).in_db(path)?;
        let active: Vec<TaskId> = {
            let mut folded = lock(&self.folded);
            folded.catch_up(&tx, path)?;
            let active = folded.tasks.values().filter(|task| task.state.is_active());
            active.map(|task| task.id).filter(|&id| is_it(id)).collect()
        };
        for id in active {
            let mut kept = read(&tx, path, id)?;
            change(&mut kept);
            let data = serde_json::to_string(&kept).expect("it has only texts for keys");
            tx.execute(
                "INSERT OR REPLACE INTO refs_read (task_id, data) VALUES (?1, ?2)",
                params![id, data],
            )
            .in_db(path)?;
        }
        tx.commit().in_db(path)
    }
}

#[cfg(test)]
mod tests {
    use crate::event::RefsRead;
    use crate::recovery::kept::{Kept, StopOf};
    use crate::store::EventStore;
    use crate::store::fixture::{Fixture, change, created, note};
    use crate::task::TaskId;
    use crate::task::TaskState::{Error, Preparing, Running, Verifying};

    fn read(commit: &str) -> RefsRead {
        RefsRead {
            as_of: 1,
            refs: [("refs/heads/main".to_owned(), commit.to_owned())].into(),
            settings: [("config core.bare".to_owned(), "sha256:0ff".to_owned())].into(),
        }
    }

    fn two_tasks(store: &mut EventStore) -> [TaskId; 2] {
        ["nook/1", "nook/2"].map(|branch| store.create_task(|_| created(branch)).unwrap().id)
    }

    #[test]
    fn the_last_refs_that_a_run_read_are_kept_until_it_ends_and_are_no_event() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let [one, other] = two_tasks(&mut store);
        assert_eq!(store.kept(one).unwrap(), Kept::default());
        let last = store.last_seq().unwrap();

        store.keep_refs_read(one, &read("a")).unwrap();
        store.keep_refs_read(one, &read("b")).unwrap();
        store.keep_refs_read(other, &read("c")).unwrap();

        assert_eq!(store.last_seq().unwrap(), last);
        for (from, to) in [(Preparing, Running), (Running, Verifying)] {
            store.change_state(one, change(from, to, "moved")).unwrap();
            store.record_note(one, note("it goes on")).unwrap();
            // The daemon that starts after a crash opens the database again.
            assert_eq!(fixture.open().kept(one).unwrap().read, Some(read("b")));
        }

        let ends = change(Verifying, Error, "it crashed");
        store.change_state(one, ends).unwrap();

        assert_eq!(store.kept(one).unwrap(), Kept::default());
        assert_eq!(store.kept(other).unwrap().read, Some(read("c")));
    }

    #[test]
    fn who_stopped_a_run_first_is_kept_whatever_else_becomes_known() {
        let mut store = Fixture::new().open();
        let [one, other] = two_tasks(&mut store);

        store.keep_stop(StopOf::User, |id| id == one);
        assert_eq!(store.kept(other).unwrap(), Kept::default());
        store.keep_stop(StopOf::Daemon, |_| true);
        store.keep_refs_read(one, &read("a")).unwrap();
        let end = change(Preparing, Error, "the end");
        store.keep_end(one, &end);

        let expected = Kept {
            read: Some(read("a")),
            ended: Some(end),
            stopped: Some(StopOf::User),
        };
        assert_eq!(store.kept(one).unwrap(), expected);
        assert_eq!(store.kept(other).unwrap().stopped, Some(StopOf::Daemon));

        store.forget_refs_read(one).unwrap();
        let expected = Kept {
            read: None,
            ..expected
        };
        assert_eq!(store.kept(one).unwrap(), expected);
        // The end of an earlier step says nothing about what starts now.
        store.keep_refs_read(one, &read("b")).unwrap();
        assert_eq!(store.kept(one).unwrap().ended, None);
    }

    #[test]
    fn nothing_is_kept_about_a_task_that_has_ended() {
        let mut store = Fixture::new().open();
        let [one, _] = two_tasks(&mut store);
        let end = change(Preparing, Error, "it failed");
        store.change_state(one, end.clone()).unwrap();

        store.keep_stop(StopOf::Daemon, |_| true);
        store.keep_end(one, &end);

        assert_eq!(store.kept(one).unwrap(), Kept::default());
    }
}
