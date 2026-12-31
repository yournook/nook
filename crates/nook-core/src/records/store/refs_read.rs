//! What is [kept](Kept) for the [recovery](crate::run::recovery) is no event, because it names
//! every branch, also that of each earlier task, and nothing needs it once the run has ended.

use std::path::Path;

use nook_protocol::event::{Event, RefsRead, StateChanged};
use rusqlite::{Connection, OptionalExtension as _, params};

use super::{EventStore, Folded, InDatabase as _, begin, lock};
use crate::Error;
use crate::records::store::kept::{Kept, StopOf};
use crate::records::task::{StoppedBy, Task, TaskId, TaskState};
use crate::system::error::describe;

pub(super) fn forget(conn: &Connection, path: &Path, id: TaskId) -> Result<(), Error> {
    conn.execute("DELETE FROM refs_read WHERE task_id = ?1", [id.get()])
        .in_db(path)?;
    Ok(())
}

fn read(conn: &Connection, path: &Path, id: TaskId) -> Result<Kept, Error> {
    let sql = "SELECT data FROM refs_read WHERE task_id = ?1";
    let row = conn.query_row(sql, [id.get()], |row| row.get::<_, String>(0));
    let Some(data) = row.optional().in_db(path)? else {
        return Ok(Kept::default());
    };
    serde_json::from_str(&data).map_err(|source| {
        let database = path.display();
        let what = format!("what is kept about task {id} in {database} is not valid");
        Error::failed(what, source)
    })
}

/// Lets no other run follow by itself if the user stopped the task before, and says so if the
/// daemon did. This is in the transaction that records the end, so no stop can come in between.
pub(super) fn heed_stop(
    conn: &Connection,
    path: &Path,
    folded: &Folded,
    id: TaskId,
    events: &mut [Event],
) -> Result<(), Error> {
    for event in events {
        // A pushed commit can start the gates again after such an end.
        if let Event::StateChanged(end) = event
            && (end.lets_nook_go_on()
                || matches!(end.stopped_by, Some(StoppedBy::Gate | StoppedBy::Commit)))
            // The task is where it was before the conversation.
            && end.back_from.is_none()
            && ({ folded.stopped.get(&id) }.is_some_and(|stops| stops.stopped == Some(StopOf::User))
                || read(conn, path, id)?.stopped == Some(StopOf::User))
        {
            if end.lets_nook_go_on() {
                end.stop_by_user();
            } else {
                // Why there is no verdict stays the reason.
                end.stopped_by = Some(StoppedBy::Person);
            }
        }
        if let Event::StateChanged(end) = event
            && failed(end)
            && let Ok(kept) = read(conn, path, id)
        {
            name_the_daemon(end, &kept, folded.stopped_by(id), folded.gate_failed(id));
        }
    }
    Ok(())
}

/// The limit of a plan is no failure.
fn failed(end: &StateChanged) -> bool {
    use StoppedBy::{Agent, AgentTimeout, Commit, Gate, Preparation};
    let by_what = [Preparation, Agent, AgentTimeout, Commit, Gate].map(Some);
    by_what.contains(&end.stopped_by) && end.usage_limit.is_none()
}

/// Does so only if the daemon stopped the run before anything had [failed]. `by` stopped it as far
/// as this daemon knows, and `gate_failed` is whether a gate of it did.
fn name_the_daemon(end: &mut StateChanged, kept: &Kept, by: Option<StopOf>, gate_failed: bool) {
    let had_failed = gate_failed || kept.ended.as_ref().is_some_and(failed);
    if by.or(kept.stopped) == Some(StopOf::Daemon) && !had_failed {
        end.stopped_by = Some(StoppedBy::Daemon);
    }
}

impl Folded {
    fn stopped_by(&self, id: TaskId) -> Option<StopOf> {
        self.stopped.get(&id)?.stopped
    }

    fn gate_failed(&self, id: TaskId) -> bool {
        let fails = |task: &Task| task.state == TaskState::Verifying && task.retries.gate_failed();
        self.tasks.get(&id).is_some_and(fails)
    }
}

impl EventStore {
    /// Replaces what the run read before, and stays until the task is not active anymore.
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

    /// Call this once what changed since and the end of the step are recorded. What changes from
    /// now on is not from the task.
    pub(crate) fn forget_refs_read(&mut self, id: TaskId) -> Result<(), Error> {
        self.keep(
            |of| of == id,
            |kept| {
                kept.read = None;
                kept.ended = None;
            },
        )?;
        lock(&self.folded).ended.remove(&id);
        Ok(())
    }

    /// The end is kept until it is recorded for the task. An error is only logged: the stores of
    /// this daemon know it all the same.
    pub(crate) fn keep_end(&mut self, id: TaskId, ended: &StateChanged) {
        if let Err(error) = self.try_keep_end(id, ended) {
            tracing::warn!(task = %id, error = describe(&error), "could not keep how a step ended");
            lock(&self.folded).ended.insert(id, ended.clone());
        }
    }

    /// Like [`keep_end`](Self::keep_end), for a caller that tries again if the database fails.
    pub(crate) fn try_keep_end(&mut self, id: TaskId, ended: &StateChanged) -> Result<(), Error> {
        let (by, gate_failed) = {
            let folded = self.folded()?;
            (folded.stopped_by(id), folded.gate_failed(id))
        };
        self.keep(
            |of| of == id,
            |kept| {
                let mut ended = ended.clone();
                if failed(&ended) {
                    name_the_daemon(&mut ended, kept, by, gate_failed);
                }
                kept.ended = Some(ended);
            },
        )
        .map(drop)
    }

    /// Asked before something costly.
    pub(crate) fn ensure_writable(&mut self, id: TaskId) -> Result<(), Error> {
        self.keep(|of| of == id, |_| {}).map(drop)
    }

    /// Called before anything of the runs is stopped. Whoever was first stays. An error is only
    /// logged: the stores of this daemon still know it, and it matters only if the daemon is gone
    /// before the runs have ended.
    ///
    /// Returns whether one of the tasks was still active. If not, their ends were recorded before
    /// this, and do not know of it.
    pub(crate) fn keep_stop(&mut self, by: StopOf, is_it: impl Fn(TaskId) -> bool) -> bool {
        // This is first, because another program can hold the lock of the database.
        let known = self.folded().map(|mut folded| {
            let active = folded.active(&is_it);
            for &id in &active {
                folded.stopped.entry(id).or_default().stop(by);
            }
            !active.is_empty()
        });
        let kept = self.keep(&is_it, |kept| kept.stop(by));
        kept.unwrap_or_else(|error| {
            let (database, error) = (self.path.display(), describe(&error));
            tracing::warn!(%database, ?by, error, "could not keep who stopped tasks");
            // Without the tasks, nobody can say that they have ended.
            known.unwrap_or(true)
        })
    }

    /// That the daemon stops the run is not forgotten. An error is only logged: a daemon that
    /// starts before the run has ended then takes the task for stopped by the user.
    pub(crate) fn forget_stop_of_user(&mut self, id: TaskId) {
        if let Err(error) = self.keep(|of| of == id, Kept::forget_stop_of_user) {
            let error = describe(&error);
            tracing::warn!(task = %id, error, "could not forget that a task was stopped");
        }
        let mut folded = lock(&self.folded);
        if let Some(stops) = folded.stopped.get_mut(&id) {
            stops.forget_stop_of_user();
            if stops.stopped.is_none() {
                folded.stopped.remove(&id);
            }
        }
    }

    /// `back` is where the task was before Nook ran it again by itself, so that Nook plans that
    /// again. This is one transaction, so a later stop finds a task that has ended.
    pub(crate) fn give_back(&mut self, id: TaskId, back: StateChanged) -> Result<Task, Error> {
        self.change_state_within(id, Vec::new(), |folded| {
            // This daemon started the run, so it knows of each stop.
            let stops = folded.stopped.get(&id);
            if stops.is_some_and(|stops| stops.stopped == Some(StopOf::User)) {
                return Err(Error::other(format!("the user has stopped task {id}")));
            }
            Ok(back)
        })
    }

    pub(crate) fn kept(&self, id: TaskId) -> Result<Kept, Error> {
        let kept = read(&self.conn, &self.path, id)?;
        let only_here = lock(&self.folded).ended.get(&id).cloned();
        Ok(Kept {
            ended: only_here.or(kept.ended),
            ..kept
        })
    }

    /// Who stopped the run first since this daemon runs, also if that could not be
    /// [kept](Self::keep_stop).
    pub(crate) fn stopped_here(&self, id: TaskId) -> Option<StopOf> {
        lock(&self.folded).stopped_by(id)
    }

    /// Changes this only for active tasks, so that nothing is there for the next run. Returns
    /// whether there was one.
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
                params![id.get(), data],
            )
            .in_db(path)?;
        }
        tx.commit().in_db(path)?;
        Ok(!active.is_empty())
    }
}

impl Folded {
    fn active(&self, is_it: impl Fn(TaskId) -> bool) -> Vec<TaskId> {
        let active = self.tasks.values().filter(|task| task.state.is_active());
        active.map(|task| task.id).filter(|&id| is_it(id)).collect()
    }
}

#[cfg(test)]
mod tests;
