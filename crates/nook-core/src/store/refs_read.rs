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
use crate::reach::compare::CloneRead;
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

    /// Keeps how the clones of other projects are that the agent of the task `id` is about to get.
    pub(crate) fn keep_others(&mut self, id: TaskId, read: &[CloneRead]) -> Result<(), Error> {
        self.keep(|of| of == id, |kept| kept.others = read.to_vec())
            .map(drop)
    }

    /// Forgets what the current run of the task `id` read, also of other projects, because what
    /// changed since is recorded. What changes from now on is not from the task, until it reads
    /// them again.
    pub(crate) fn forget_refs_read(&mut self, id: TaskId) -> Result<(), Error> {
        self.keep(
            |of| of == id,
            |kept| {
                kept.read = None;
                kept.others.clear();
            },
        )
        .map(drop)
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
        let kept = self.keep(&is_it, |kept| kept.stop(by));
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

    /// Forgets that the user stops the run of the task `id`, which goes on. That the daemon stops it
    /// stays. An error is only logged: a daemon that starts before the run has ended then takes the
    /// task for stopped by the user, and a person can check it again.
    pub(crate) fn forget_stop_of_user(&mut self, id: TaskId) {
        if let Err(error) = self.keep(|of| of == id, Kept::forget_stop_of_user) {
            let error = describe(&error);
            tracing::warn!(task = %id, error, "could not forget that a task was stopped");
        }
        lock(&self.folded).stopped.remove(&id);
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
mod tests;
