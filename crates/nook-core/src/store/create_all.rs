//! Creating and changing several tasks in one transaction, which can be looked at first.

use std::collections::BTreeMap;
use std::path::Path;
use std::slice;

use rusqlite::Transaction;
use tokio::sync::watch;

use super::{EventStore, Folded, InDatabase as _, begin, insert, lock};
use crate::Error;
use crate::event::Event;
use crate::queue;
use crate::task::fold::fold_unarranged;
use crate::task::{Task, TaskId};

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
mod tests {
    use crate::event::{Event, TaskCreated};
    use crate::store::fixture::{Fixture, created};
    use crate::task::{Task, TaskId, TaskState};

    fn waiting(branch: &str, after: &[TaskId]) -> TaskCreated {
        TaskCreated {
            state: TaskState::Waiting,
            after: after.to_vec(),
            ..created(branch)
        }
    }

    fn queued(branch: &str) -> TaskCreated {
        TaskCreated {
            state: TaskState::Queued,
            ..created(branch)
        }
    }

    #[test]
    fn an_attempt_shows_the_tasks_as_they_would_be_and_records_nothing_by_itself() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        store.create_task(|_| created("nook/1")).unwrap();
        let before = store.last_seq().unwrap();
        let recorded = store.recorded.subscribe();
        let mut create = |is_recorded| {
            let mut attempt = store.attempt().unwrap();
            assert_eq!(attempt.tasks().len(), 1);
            let first = attempt.next_id();
            let second = TaskId::new(first.get() + 1).unwrap();
            let events = vec![
                (first, Event::TaskCreated(queued("nook/2"))),
                (second, Event::TaskCreated(waiting("nook/3", &[first]))),
            ];
            attempt.add(events).unwrap();
            let made: Vec<_> = attempt.tasks().values().skip(1).cloned().collect();
            if is_recorded {
                attempt.record().unwrap();
            }
            made
        };
        let said = |tasks: &[Task]| -> Vec<_> {
            let of = |task: &Task| {
                let place = task.turn.as_ref().and_then(|turn| turn.place);
                (task.id.get(), place, task.held_back_by.len())
            };
            tasks.iter().map(of).collect()
        };

        let tried = create(false);

        assert_eq!(said(&tried), [(2, Some(1), 0), (3, Some(2), 1)]);
        assert!(!recorded.has_changed().unwrap());
        let made = create(true);
        assert_eq!(said(&made), said(&tried));
        assert!(recorded.has_changed().unwrap());
        assert_eq!(store.last_seq().unwrap(), before + 2);
        assert_eq!(fixture.open().tasks().unwrap()[1..], made);
    }

    #[test]
    fn if_one_cannot_be_created_none_is() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let mut attempt = store.attempt().unwrap();
        let id = |id| TaskId::new(id).unwrap();
        // The last one can be created, which does not make up for the one before it.
        let events = [(1, "same"), (2, "same"), (3, "other")];
        let events = events.map(|(task, branch)| (id(task), Event::TaskCreated(queued(branch))));
        attempt.add(events.into()).unwrap();
        assert_eq!(
            attempt.record().unwrap_err().to_string(),
            "the branch \"same\" is already used by task 1"
        );
        assert_eq!(store.tasks().unwrap(), []);
        assert_eq!(fixture.open().tasks().unwrap(), []);
    }
}
