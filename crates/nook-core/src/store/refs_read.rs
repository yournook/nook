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
use crate::retry_stop::RunEnd;
use crate::task::{StoppedBy, Task, TaskId, TaskState};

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
/// come in between. A run that failed after somebody stopped it, or for which nobody can tell, says
/// nothing about [what is outside of its task](RunEnd). One that had failed before that does.
pub(super) fn heed_stop(
    conn: &Connection,
    path: &Path,
    folded: &Folded,
    id: TaskId,
    events: &mut [Event],
) -> Result<(), Error> {
    for event in events {
        // What a person pushed can start the gates again after an end without a verdict.
        if let Event::StateChanged(end) = event
            && (end.lets_nook_go_on()
                || matches!(end.stopped_by, Some(StoppedBy::Gate | StoppedBy::Commit)))
            // It is where it was before the conversation that the user stopped.
            && end.back_from.is_none()
            && ({ folded.stopped.get(&id) }.is_some_and(|stops| stops.stopped == Some(StopOf::User))
                || read(conn, path, id)?.stopped == Some(StopOf::User))
        {
            if end.lets_nook_go_on() {
                end.stop_by_user();
            } else {
                // Why there is no verdict stays the reason, and the run does not count as failed.
                end.stopped_by = Some(StoppedBy::Person);
            }
        }
        if let Event::StateChanged(end) = event
            && (end.run_end == Some(RunEnd::Failed) || end.interrupted)
        {
            let kept = read(conn, path, id).ok();
            Known::of(folded, id).say_how_it_ended(end, kept.as_ref());
        }
    }
    Ok(())
}

/// What the stores of this daemon know about the current run of a task, whatever could be kept.
#[derive(Clone, Copy)]
struct Known {
    is_stopped: bool,
    /// Who stopped it.
    by: Option<StopOf>,
    /// Whether it [failed](EventStore::note_failed) before that.
    failed: bool,
    gate_failed: bool,
}

impl Known {
    fn of(folded: &Folded, id: TaskId) -> Self {
        let fails = |task: &Task| task.state == TaskState::Verifying && task.retries.gate_failed();
        Self {
            is_stopped: folded.stopped.contains_key(&id),
            by: folded.stopped.get(&id).and_then(|stops| stops.stopped),
            failed: folded.failed.contains(&id),
            gate_failed: folded.tasks.get(&id).is_some_and(fails),
        }
    }

    /// Says in `end` how the run ended, of which that is `kept`, if it could be read. If it does not
    /// count as failed only because the daemon stopped, that is also what stopped the task.
    fn say_how_it_ended(self, end: &mut StateChanged, kept: Option<&Kept>) {
        let run_end = kept.and_then(|kept| self.run_end(kept, end));
        let by = self.by.or(kept.and_then(|kept| kept.stopped));
        if by == Some(StopOf::Daemon) && end.run_end.is_some() && run_end.is_none() {
            end.stopped_by = end.stopped_by.map(|_| StoppedBy::Daemon);
        }
        end.run_end = run_end;
    }

    /// How the run, of which that is `kept`, ended with `end`. If somebody stopped it, it failed only
    /// if it had failed before that, and then it did also if `end` says no more than that it was
    /// stopped.
    fn run_end(self, kept: &Kept, end: &StateChanged) -> Option<RunEnd> {
        let ended = kept.ended.as_ref();
        // An end that is kept after the stop does not say that it failed. With a gate that did, the
        // run fails whatever the others say.
        let had_failed = self.failed
            || self.gate_failed
            || ended.is_some_and(|it| it.run_end == Some(RunEnd::Failed));
        let is_stopped = self.is_stopped || kept.stopped.is_some();
        match end.run_end {
            Some(RunEnd::Failed) if is_stopped => had_failed.then_some(RunEnd::Failed),
            None if end.interrupted => had_failed.then_some(RunEnd::Failed),
            run_end => run_end,
        }
    }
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

    /// Forgets what the current run of the task `id` read, also of other projects, and how its last
    /// step ended, because what changed since and that end are recorded. What changes from now on is
    /// not from the task, until it reads them again.
    pub(crate) fn forget_refs_read(&mut self, id: TaskId) -> Result<(), Error> {
        self.keep(
            |of| of == id,
            |kept| {
                kept.read = None;
                kept.others.clear();
                kept.ended = None;
            },
        )?;
        lock(&self.folded).ended.remove(&id);
        Ok(())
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
        let known = Known::of(&*self.folded()?, id);
        self.keep(
            |of| of == id,
            |kept| {
                let mut ended = ended.clone();
                known.say_how_it_ended(&mut ended, Some(kept));
                kept.ended = Some(ended);
            },
        )
        .map(drop)
    }

    /// Fails if nothing can be recorded about the active task `id` now, before a caller that tries again
    /// then does something costly.
    pub(crate) fn ensure_writable(&mut self, id: TaskId) -> Result<(), Error> {
        self.keep(|of| of == id, |_| {}).map(drop)
    }

    /// The current run of the task `id` has failed, unless somebody had stopped it. That holds until
    /// its end is recorded, whoever stops it from now on. Only this daemon knows it.
    pub(crate) fn note_failed(&mut self, id: TaskId) {
        let mut folded = lock(&self.folded);
        if !folded.stopped.contains_key(&id) {
            folded.failed.insert(id);
        }
    }

    /// The current run of the task `id` did not [fail](Self::note_failed) by itself.
    pub(crate) fn forget_failed(&mut self, id: TaskId) {
        lock(&self.folded).failed.remove(&id);
    }

    /// Keeps that `by` stops the runs of the tasks that `is_it` holds for, before anything of them
    /// is stopped. Whoever was first stays. An error is only logged: the runs are stopped all the
    /// same, the stores of this daemon still know it, and it matters only if the daemon is gone
    /// before they have ended.
    ///
    /// Returns whether one of the tasks was still active. If not, their ends were recorded before
    /// this, and do not know of it.
    pub(crate) fn keep_stop(&mut self, by: StopOf, is_it: impl Fn(TaskId) -> bool) -> bool {
        // First, because another program can hold the lock of the database until the runs have
        // ended.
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

    /// Forgets that the user stops the run of the task `id`, which goes on. That the daemon stops it
    /// stays. An error is only logged: a daemon that starts before the run has ended then takes the
    /// task for stopped by the user, and a person can check it again.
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

    /// Brings the task `id` with `back` to where it was before Nook began to run it again by itself,
    /// so that Nook plans that again.
    ///
    /// # Errors
    ///
    /// Fails as [`change_state`](Self::change_state) does, and if the user has stopped the task: it
    /// ends as stopped then, and Nook plans nothing. A stop that comes later finds a task that has
    /// ended, because this is one transaction.
    pub(crate) fn give_back(&mut self, id: TaskId, back: StateChanged) -> Result<Task, Error> {
        self.change_state_within(id, Vec::new(), |folded| {
            // Only this daemon can have started the run, so it knows of each stop.
            let stops = folded.stopped.get(&id);
            if stops.is_some_and(|stops| stops.stopped == Some(StopOf::User)) {
                return Err(Error::other(format!("the user has stopped task {id}")));
            }
            Ok(back)
        })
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

    /// Who stopped the current run of the task `id` first since this daemon runs, also if that could
    /// not be [kept](Self::keep_stop).
    pub(crate) fn stopped_here(&self, id: TaskId) -> Option<StopOf> {
        Known::of(&lock(&self.folded), id).by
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
