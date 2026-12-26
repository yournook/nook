//! What is [kept](Kept) about each run that is still on, for the [recovery](crate::recovery)
//! after the daemon stopped: what the refs and the Git settings were before its agent or its
//! checks, how those ended, and who stopped it. It is no event, because it names every branch,
//! also that of each earlier task, and nothing needs it once the run has ended.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension as _, params};

use super::{EventStore, Folded, InDatabase as _, begin, lock};
use crate::Error;
use crate::error::describe;
use crate::event::{Event, RefsRead, StateChanged};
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

/// Lets no other run follow by itself after an end of a run among `events` of the task `id`, if the
/// user stopped the task before. It is part of the transaction that records the end, so no stop can
/// come in between.
pub(super) fn heed_stop(
    conn: &Connection,
    path: &Path,
    folded: &Folded,
    id: TaskId,
    events: &mut [Event],
) -> Result<(), Error> {
    for event in events {
        if let Event::StateChanged(end) = event
            && end.lets_nook_go_on()
            // It is where it was before the conversation that the user stopped.
            && end.back_from.is_none()
            && (folded.stopped.contains(&id)
                || read(conn, path, id)?.stopped == Some(StopOf::User))
        {
            end.stop_by_user();
        }
    }
    Ok(())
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
        )?;
        lock(&self.folded).ended.remove(&id);
        Ok(())
    }

    /// Forgets what the current run of the task `id` read, because what changed since is recorded.
    /// What changes from now on is not from the task, until it reads them again.
    pub(crate) fn forget_refs_read(&mut self, id: TaskId) -> Result<(), Error> {
        self.keep(|of| of == id, |kept| kept.read = None).map(drop)
    }

    /// Keeps that the agent or the checks of the task `id` `ended` so, until that is recorded for
    /// the task. An error is only logged: the stores of this daemon know it all the same, and it
    /// matters only if the daemon stops before that.
    pub(crate) fn keep_end(&mut self, id: TaskId, ended: &StateChanged) {
        if let Err(error) = self.try_keep_end(id, ended) {
            tracing::warn!(task = %id, error = describe(&error), "could not keep how a step ended");
            lock(&self.folded).ended.insert(id, ended.clone());
        }
    }

    /// Like [`keep_end`](Self::keep_end), for a caller that tries again if the database fails.
    pub(crate) fn try_keep_end(&mut self, id: TaskId, ended: &StateChanged) -> Result<(), Error> {
        self.keep(|of| of == id, |kept| kept.ended = Some(ended.clone()))
            .map(drop)
    }

    /// Keeps that `by` stops the runs of the tasks that `is_it` holds for, before anything of them
    /// is stopped. Whoever was first stays. An error is only logged: the runs are stopped all the
    /// same, the stores of this daemon still know what the user stopped, and it matters only if
    /// the daemon is gone before they have ended.
    ///
    /// Returns whether one of the tasks was still active. If not, their ends were recorded before
    /// this, and do not know of it.
    pub(crate) fn keep_stop(&mut self, by: StopOf, is_it: impl Fn(TaskId) -> bool) -> bool {
        let kept = self.keep(&is_it, |kept| {
            kept.stopped.get_or_insert(by);
        });
        let error = match kept {
            Ok(was_active) => return was_active,
            Err(error) => error,
        };
        let database = self.path.display();
        tracing::warn!(%database, ?by, error = describe(&error), "could not keep who stopped tasks");
        // Without the tasks, nobody can say that they have ended.
        let Ok(mut folded) = self.folded() else {
            return true;
        };
        let active = folded.active(is_it);
        if by == StopOf::User {
            folded.stopped.extend(&active);
        }
        !active.is_empty()
    }

    /// What is kept about the current run of the task `id`, which is nothing if the task is not
    /// active.
    pub(crate) fn kept(&self, id: TaskId) -> Result<Kept, Error> {
        let kept = read(&self.conn, &self.path, id)?;
        let only_here = lock(&self.folded).ended.get(&id).cloned();
        Ok(Kept {
            ended: only_here.or(kept.ended),
            ..kept
        })
    }

    /// Makes `change` to what is kept about each active task that `is_it` holds for. A task that
    /// has ended meanwhile is left out, so that nothing is there for its next run. Returns whether
    /// there was one.
    fn keep(
        &mut self,
        is_it: impl Fn(TaskId) -> bool,
        change: impl Fn(&mut Kept),
    ) -> Result<bool, Error> {
        let path = &self.path;
        let tx = begin(&mut self.conn).in_db(path)?;
        let active = {
            let mut folded = lock(&self.folded);
            folded.catch_up(&tx, path)?;
            folded.active(is_it)
        };
        for &id in &active {
            let mut kept = read(&tx, path, id)?;
            change(&mut kept);
            let data = serde_json::to_string(&kept).expect("it has only texts for keys");
            tx.execute(
                "INSERT OR REPLACE INTO refs_read (task_id, data) VALUES (?1, ?2)",
                params![id, data],
            )
            .in_db(path)?;
        }
        tx.commit().in_db(path)?;
        Ok(!active.is_empty())
    }
}

impl Folded {
    /// The active tasks that `is_it` holds for.
    fn active(&self, is_it: impl Fn(TaskId) -> bool) -> Vec<TaskId> {
        let active = self.tasks.values().filter(|task| task.state.is_active());
        active.map(|task| task.id).filter(|&id| is_it(id)).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::config::Failure;
    use crate::event::{Event, RefsRead, StateChanged};
    use crate::limit_wait::LimitStep;
    use crate::recovery::kept::{Kept, StopOf};
    use crate::store::fixture::{Fixture, change, created, note};
    use crate::store::{EventStore, Stores};
    use crate::task::TaskId;
    use crate::task::TaskState::{self, Error, Failed, Passed, Preparing, Running, Verifying};
    use crate::task::event::samples::sample_limit;
    use crate::transition::Trigger;

    /// Refuses all that is kept.
    const REFUSES: &str = "CREATE TRIGGER refusal BEFORE INSERT ON refs_read
                           BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";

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

    /// As on a full disk. The daemon still has to record it once there is room.
    #[test]
    fn how_a_step_ended_is_known_to_the_same_daemon_also_if_it_cannot_be_kept() {
        let fixture = Fixture::new();
        let stores = Stores::new(fixture.nook.clone());
        let mut store = stores.open(&fixture.project).unwrap();
        let [one, other] = two_tasks(&mut store);
        let end = change(Preparing, Error, "the end");
        let refuse = |store: &EventStore| store.conn().execute_batch(REFUSES).unwrap();
        let allow = |store: &EventStore| {
            let drops = "DROP TRIGGER refusal";
            store.conn().execute_batch(drops).unwrap();
        };
        refuse(&store);

        store.keep_end(one, &end);

        let of_this_daemon = stores.open(&fixture.project).unwrap();
        let kept = of_this_daemon.kept(one).unwrap();
        assert_eq!(kept.ended, Some(end.clone()));
        assert_eq!(store.kept(other).unwrap(), Kept::default());
        assert_eq!(fixture.open().kept(one).unwrap(), Kept::default());

        // The next step of the run has another end.
        allow(&store);
        store.keep_refs_read(one, &read("a")).unwrap();
        assert_eq!(store.kept(one).unwrap().ended, None);

        refuse(&store);
        store.keep_end(one, &end);
        allow(&store);
        store.change_state(one, end).unwrap();
        assert_eq!(store.kept(one).unwrap(), Kept::default());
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
        // Whoever stops it is told that it had ended before.
        assert!(!store.keep_stop(StopOf::User, |id| id == one));
        assert!(store.keep_stop(StopOf::User, |id| id != one));
    }

    /// The end of a run that failed in the state `from`, whose agent had reached a limit.
    fn fails(from: TaskState) -> StateChanged {
        let end = change(from, Error, "it failed").with_usage_limit(Some(sample_limit()));
        end.with_failure(Some(Failure::Agent))
    }

    /// The last change of the state of the task `id`, as it was recorded.
    fn last(store: &EventStore, id: TaskId) -> StateChanged {
        let events = store.events(id).unwrap().into_iter().rev();
        let mut changes = events.filter_map(|recorded| match recorded.event {
            Event::StateChanged(change) => Some(change),
            _ => None,
        });
        changes.next().unwrap()
    }

    /// What is recorded as the `end` of a task that `by` stopped before.
    fn ends_after_stop(by: StopOf, end: &StateChanged) -> StateChanged {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let [one, _] = two_tasks(&mut store);
        let begins = change(Preparing, end.from, "moved");
        store.change_state(one, begins).unwrap();
        assert!(store.keep_stop(by, |id| id == one));
        store.change_state(one, end.clone()).unwrap();
        last(&store, one)
    }

    #[test]
    fn nothing_follows_by_itself_after_an_end_that_is_recorded_after_a_stop_by_the_user() {
        let retried = fails(Running);
        let resumed = fails(Running).with_failure(None).waiting_for_limit(true);
        let resumed_again = StateChanged {
            limit_step: Some(LimitStep::StillWaits),
            ..resumed.clone()
        };
        let checks = StateChanged {
            to: Failed,
            ..fails(Verifying)
        };
        for end in [retried, resumed, resumed_again, checks] {
            assert_eq!(ends_after_stop(StopOf::Daemon, &end), end);
            // What came of the run is still there.
            let expected = StateChanged {
                reason: "it failed; the user stopped the task".to_owned(),
                interrupted: true,
                failure: None,
                limit_step: None,
                ..end.clone()
            };
            assert_eq!(ends_after_stop(StopOf::User, &end), expected);
        }

        // Nothing would follow these, so the stop changes nothing about them.
        let passed = change(Verifying, Passed, "all is well");
        assert_eq!(ends_after_stop(StopOf::User, &passed), passed);
        let failed = fails(Running).with_failure(None);
        assert_eq!(ends_after_stop(StopOf::User, &failed), failed);
        // The task is where it was before the conversation that the user stopped.
        let back = StateChanged::back_to(fails(Running));
        assert!(back.failure.is_some());
        assert_eq!(ends_after_stop(StopOf::User, &back), back);
    }

    #[test]
    fn a_stop_counts_only_for_its_task_and_only_until_the_run_has_ended() {
        for is_refused in [false, true] {
            let fixture = Fixture::new();
            let mut store = fixture.open();
            let [one, other] = two_tasks(&mut store);
            if is_refused {
                store.conn().execute_batch(REFUSES).unwrap();
            }
            assert!(store.keep_stop(StopOf::User, |id| id == one));

            store.change_state(other, fails(Preparing)).unwrap();
            assert_eq!(last(&store, other), fails(Preparing), "{is_refused}");
            // Another state is not the end.
            let runs = change(Preparing, Running, "moved");
            store.change_state(one, runs).unwrap();
            store.change_state(one, fails(Running)).unwrap();
            assert_eq!(last(&store, one).failure, None, "{is_refused}");

            let again = StateChanged::new(Error, Trigger::Resume, "again".to_owned());
            store.change_state(one, again.unwrap()).unwrap();
            assert_eq!(store.task(one).unwrap().state, Preparing);
            store.change_state(one, fails(Preparing)).unwrap();
            assert_eq!(last(&store, one), fails(Preparing), "{is_refused}");
        }
    }

    #[test]
    fn a_stop_that_cannot_be_kept_is_known_to_each_store_of_the_daemon() {
        for by in [StopOf::User, StopOf::Daemon] {
            let fixture = Fixture::new();
            let stores = Stores::new(fixture.nook.clone());
            let [mut stops, mut runs] = [(); 2].map(|()| stores.open(&fixture.project).unwrap());
            let [one, _] = two_tasks(&mut runs);
            runs.conn().execute_batch(REFUSES).unwrap();

            assert!(stops.keep_stop(by, |id| id == one));
            assert_eq!(runs.kept(one).unwrap(), Kept::default());
            runs.change_state(one, fails(Preparing)).unwrap();

            let is_retried = last(&runs, one).failure.is_some();
            assert_eq!(is_retried, by == StopOf::Daemon, "{by:?}");
            assert!(!stops.keep_stop(by, |id| id == one), "{by:?}");
        }
    }

    /// As while another program makes a backup of it.
    #[test]
    fn a_stop_while_the_database_is_locked_says_whether_the_task_had_ended() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let [ended, runs] = two_tasks(&mut store);
        store.change_state(ended, fails(Preparing)).unwrap();
        let other = fixture.open();
        other.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
        // The lock stays, so there is nothing to wait for.
        store.conn().busy_timeout(Duration::ZERO).unwrap();

        assert!(!store.keep_stop(StopOf::User, |id| id == ended));
        assert!(store.keep_stop(StopOf::User, |id| id == runs));

        other.conn().execute_batch("ROLLBACK").unwrap();
        store.change_state(runs, fails(Preparing)).unwrap();
        assert_eq!(last(&store, runs).failure, None);
    }
}
