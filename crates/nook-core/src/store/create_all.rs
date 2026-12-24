//! Creating several tasks in one transaction.

use std::collections::BTreeMap;

use super::{EventStore, InDatabase as _, begin, insert, lock};
use crate::Error;
use crate::event::{Event, TaskCreated};
use crate::queue;
use crate::task::fold::fold_unarranged;
use crate::task::{Task, TaskId};

impl EventStore {
    /// Creates the tasks that `init` returns, all of them or none, and returns them in the
    /// same order. The first one gets the task ID that `init` is given, and each other one the
    /// next. `init` is also given the tasks that there are.
    ///
    /// With `only_try`, nothing is recorded, and the tasks are returned as they would be.
    ///
    /// None of them can be active: a task that needs another of them would otherwise be
    /// judged before that one is there.
    ///
    /// # Errors
    ///
    /// Returns the error of `init` and the errors of [`EventStore::create_task`].
    pub(crate) fn create_all(
        &mut self,
        only_try: bool,
        init: impl FnOnce(&BTreeMap<TaskId, Task>, TaskId) -> Result<Vec<TaskCreated>, Error>,
    ) -> Result<Vec<Task>, Error> {
        let path = &self.path;
        // It is rolled back when it is dropped without a commit.
        let tx = begin(&mut self.conn).in_db(path)?;
        let mut then = {
            let mut folded = lock(&self.folded);
            folded.catch_up(&tx, path)?;
            folded.clone()
        };
        let mut ids = Vec::new();
        for created in init(&then.tasks, then.next_id())? {
            then.ensure_can_create(&created)?;
            let id = then.next_id();
            let recorded = insert(&tx, id, Event::TaskCreated(created)).in_db(path)?;
            // They are arranged below, once all are there.
            let _ = fold_unarranged(&mut then.tasks, &recorded);
            then.last_task = Some(id);
            ids.push(id);
        }
        queue::arrange(&mut then.tasks);
        if !only_try {
            tx.commit().in_db(path)?;
            self.recorded.send_replace(());
        }
        Ok({ ids.iter() }
            .filter_map(|id| then.tasks.remove(id))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use crate::event::TaskCreated;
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
    fn a_try_returns_the_tasks_as_they_would_be_and_records_nothing() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        store.create_task(|_| created("nook/1")).unwrap();
        let before = store.last_seq().unwrap();
        let recorded = store.recorded.subscribe();
        let mut create = |only_try| {
            let made = store.create_all(only_try, |there, first| {
                assert_eq!(there.len(), 1);
                Ok(vec![queued("nook/2"), waiting("nook/3", &[first])])
            });
            made.unwrap()
        };
        let said = |tasks: &[Task]| -> Vec<_> {
            let of = |task: &Task| {
                let place = task.turn.as_ref().and_then(|turn| turn.place);
                (task.id.get(), place, task.held_back_by.len())
            };
            tasks.iter().map(of).collect()
        };

        let tried = create(true);

        assert_eq!(said(&tried), [(2, Some(1), 0), (3, Some(2), 1)]);
        assert!(!recorded.has_changed().unwrap());
        let made = create(false);
        assert_eq!(said(&made), said(&tried));
        assert!(recorded.has_changed().unwrap());
        assert_eq!(store.last_seq().unwrap(), before + 2);
        assert_eq!(fixture.open().tasks().unwrap()[1..], made);
    }

    #[test]
    fn if_one_cannot_be_created_none_is() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let refused = store.create_all(false, |_, _| Ok(vec![queued("same"), queued("same")]));
        assert_eq!(
            refused.unwrap_err().to_string(),
            "the branch \"same\" is already used by task 1"
        );
        assert_eq!(store.tasks().unwrap(), []);
        assert_eq!(fixture.open().tasks().unwrap(), []);
    }
}
