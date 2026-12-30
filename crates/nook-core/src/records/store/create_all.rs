//! Creating and changing several tasks in one transaction, which can be looked at first.

use std::collections::BTreeMap;
use std::path::Path;
use std::slice;

use nook_protocol::event::Event;
use rusqlite::Transaction;
use tokio::sync::watch;

use super::{EventStore, Folded, InDatabase as _, begin, insert, lock};
use crate::Error;
use crate::records::queue;
use crate::records::task::fold::fold_unarranged;
use crate::records::task::{Task, TaskId};

/// Events that are recorded together by [`Attempt::record`]. Without that, none of them is.
/// Nothing else can be recorded in the project meanwhile.
pub(crate) struct Attempt<'a> {
    /// It is rolled back when it is dropped without a commit.
    tx: Transaction<'a>,
    path: &'a Path,
    recorded: &'a watch::Sender<()>,
    then: Folded,
    /// Why a task that was added cannot be created.
    refused: Option<Error>,
}

impl EventStore {
    /// Begins with the tasks as they are.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails.
    pub(crate) fn attempt(&mut self) -> Result<Attempt<'_>, Error> {
        let path = &self.path;
        let tx = begin(&mut self.conn).in_db(path)?;
        let then = {
            let mut folded = lock(&self.folded);
            folded.catch_up(&tx, path)?;
            folded.clone()
        };
        Ok(Attempt {
            tx,
            path,
            recorded: &self.recorded,
            then,
            refused: None,
        })
    }
}

impl Attempt<'_> {
    /// The tasks as they are with everything that was added.
    pub(crate) fn tasks(&self) -> &BTreeMap<TaskId, Task> {
        &self.then.tasks
    }

    /// The ID for the next task that is created. Each one after it gets the next number.
    pub(crate) fn next_id(&self) -> TaskId {
        self.then.next_id()
    }

    /// Adds `events` in their order, each with what it means for the other tasks. One that creates
    /// a task has the ID of that.
    ///
    /// None of the events can make a task active, because that is not checked here.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails.
    pub(crate) fn add(&mut self, events: Vec<(TaskId, Event)>) -> Result<(), Error> {
        for (id, event) in events {
            if let Event::TaskCreated(created) = &event {
                let refused = self.then.ensure_can_create(created).err();
                self.refused = self.refused.take().or(refused);
            }
            let settled = self.then.settle(id, slice::from_ref(&event))?;
            for (id, event) in [(id, event)].into_iter().chain(settled) {
                let recorded = insert(&self.tx, id, event).in_db(self.path)?;
                // They are arranged below, once all are there.
                let _ = fold_unarranged(&mut self.then.tasks, &recorded);
            }
        }
        queue::arrange(&mut self.then.tasks);
        Ok(())
    }

    /// Records everything that was added.
    ///
    /// # Errors
    ///
    /// Fails if the path of a new worktree is not UTF-8, if a task that has not been closed uses
    /// the branch or the worktree of a new one, and if SQLite fails. Nothing is recorded then.
    pub(crate) fn record(self) -> Result<(), Error> {
        if let Some(refused) = self.refused {
            return Err(refused);
        }
        self.tx.commit().in_db(self.path)?;
        self.recorded.send_replace(());
        Ok(())
    }
}

#[cfg(test)]
mod tests;
